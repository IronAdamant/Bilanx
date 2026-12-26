//! Dual-binary differential equivalence runner and fast corpus replay engine.
//!
//! First-principles design: executes `--ref-cmd` and `--target-cmd` strictly as
//! argv arrays via `velum::os_tools::run_with_deadline` (never through a shell),
//! feeds identical inputs via stdin or an ephemeral `{input}` temp file cleaned
//! in `Drop`, compares outputs under an explicit `CompareMode`, shrinks every
//! divergence with bounded `DeltaShrinker`, and unconditionally fails closed
//! whenever `cases_executed == 0`.

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::adapters::{
    checked_deadline, safe_timeout_ms, safe_timeout_secs, untrusted_binary_env, LedgerItem,
};
use crate::compare::{
    CompareMode, ComparisonOutcome, DivergenceDetail, ExecutionOutput, OutputComparator,
};
use crate::corpus::{RegressionCorpus, ReproducerRecord};
use crate::mutator::{GeneratorMode, InputMutator};
use crate::receipt::{DivergenceReceipt, ReceiptStatus, RunMode};
use crate::shrinker::{DeltaShrinker, DEFAULT_MAX_SHRINK_STEPS, DEFAULT_SHRINK_TIMEOUT_MS};
use crate::velum::crypto::id_hex;
use crate::velum::os_tools::{probe_binary, run_with_deadline, ToolLedgerState};

/// Default per-case execution timeout (2 seconds).
pub const DEFAULT_CASE_TIMEOUT_MS: u64 = 2000;
/// Default overall replay budget (`wait_ms = 5000 ms`).
pub const DEFAULT_REPLAY_WAIT_MS: u64 = 5000;
/// Maximum captured stdout/stderr bytes per binary invocation (1 MiB).
const MAX_CAPTURE_BYTES: usize = 1024 * 1024;
/// Default cap on distinct shrunk reproducers captured in one campaign.
pub const DEFAULT_MAX_REPRODUCERS: usize = 5;

/// Configuration for a bounded dual-binary differential campaign (`bilanx run`).
#[derive(Debug, Clone)]
pub struct DualRunConfig {
    pub ref_cmd: Vec<String>,
    pub target_cmd: Vec<String>,
    pub compare: CompareMode,
    pub generator: GeneratorMode,
    pub cases: u64,
    pub seed: u64,
    pub corpus_dir: Option<PathBuf>,
    pub case_timeout_ms: u64,
    pub max_seconds: Option<u64>,
    pub max_shrink_steps: usize,
    pub shrink_timeout_ms: u64,
    pub max_reproducers: usize,
}

impl DualRunConfig {
    /// Builds a config with safe bounded defaults for a differential campaign.
    pub fn new(ref_cmd: Vec<String>, target_cmd: Vec<String>) -> Self {
        Self {
            ref_cmd,
            target_cmd,
            compare: CompareMode::Bytes,
            generator: GeneratorMode::Bytes,
            cases: 100,
            seed: InputMutator::generate_default_seed(),
            corpus_dir: None,
            case_timeout_ms: DEFAULT_CASE_TIMEOUT_MS,
            max_seconds: None,
            max_shrink_steps: DEFAULT_MAX_SHRINK_STEPS,
            shrink_timeout_ms: DEFAULT_SHRINK_TIMEOUT_MS,
            max_reproducers: DEFAULT_MAX_REPRODUCERS,
        }
    }
}

/// Configuration for fast persisted-corpus regression replay (`bilanx replay`).
#[derive(Debug, Clone)]
pub struct ReplayConfig {
    pub ref_cmd: Vec<String>,
    pub target_cmd: Vec<String>,
    pub compare: CompareMode,
    pub wait_ms: u64,
    pub case_timeout_ms: u64,
    /// When `false` (MCP `bilanx_replay`), performs zero disk writes.
    pub write_receipt: bool,
}

impl ReplayConfig {
    /// Builds a CLI replay config with standard `wait_ms = 5000 ms` and receipt write.
    pub fn new(ref_cmd: Vec<String>, target_cmd: Vec<String>) -> Self {
        Self {
            ref_cmd,
            target_cmd,
            compare: CompareMode::Bytes,
            wait_ms: DEFAULT_REPLAY_WAIT_MS,
            case_timeout_ms: DEFAULT_CASE_TIMEOUT_MS,
            write_receipt: true,
        }
    }
}

/// Pure-`std` command-line tokenizer producing an argv array without shell invocation.
///
/// Preserves Windows path backslashes while supporting single- and double-quoted args.
pub fn split_command_argv(raw: &str) -> Result<Vec<String>, String> {
    if raw.contains('\0') {
        return Err("command contains NUL byte".to_string());
    }
    let (mut args, mut cur, mut in_tok, mut quote) = (Vec::new(), String::new(), false, None);
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some('"') if ch == '\\' && chars.peek() == Some(&'"') => {
                chars.next();
                cur.push('"');
            }
            Some(_) => cur.push(ch),
            None if ch.is_ascii_whitespace() => {
                if in_tok {
                    args.push(std::mem::take(&mut cur));
                    in_tok = false;
                }
            }
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                in_tok = true;
            }
            None => {
                cur.push(ch);
                in_tok = true;
            }
        }
    }
    if quote.is_some() {
        return Err("unterminated quote in command string".to_string());
    }
    if in_tok {
        args.push(cur);
    }
    if args.is_empty() {
        return Err("command must not be empty".to_string());
    }
    Ok(args)
}

/// Runs differential equivalence campaigns and regression replays between two binaries.
#[derive(Debug, Clone)]
pub struct DualBinaryRunner {
    project_root: PathBuf,
    corpus: RegressionCorpus,
}

impl DualBinaryRunner {
    /// Constructs a runner targeting `project_root` and externalized `corpus`.
    pub fn new(project_root: PathBuf, corpus: RegressionCorpus) -> Self {
        Self {
            project_root,
            corpus,
        }
    }

    /// Executes a bounded dual-binary differential campaign and shrinks any divergences.
    pub fn run(&self, config: &DualRunConfig) -> DivergenceReceipt {
        let prov = DivergenceReceipt::stamp_git_provenance(&self.project_root);
        let cmp_str = config.compare.as_str();
        let fail = |msg: &str| fail_receipt(prov.clone(), cmp_str, config.seed, msg);
        if let Err(e) = self.corpus.validate_store() {
            return fail(&e.to_string());
        }
        if config.cases == 0 {
            return fail("cases_executed == 0 (fail-closed)");
        }
        if config.max_seconds == Some(0) || config.case_timeout_ms == 0 {
            return fail("max_seconds or case_timeout_ms == 0 (fail-closed)");
        }
        if let Err(msg) = validate_command_pair(&config.ref_cmd, &config.target_cmd) {
            return fail(&msg);
        }
        let seeds = match &config.corpus_dir {
            Some(dir) => match RegressionCorpus::load_seed_dir(dir) {
                Ok(s) => s,
                Err(e) => return fail(&e),
            },
            None => Vec::new(),
        };

        let (cases, divs, repros, err) = self.execute_campaign(config, seeds);
        let receipt = finish_receipt(prov, cmp_str, config.seed, cases, divs, repros, err, None);
        let _ = receipt.write_to_store(&self.corpus);
        receipt
    }

    fn execute_campaign(
        &self,
        config: &DualRunConfig,
        seeds: Vec<Vec<u8>>,
    ) -> (u64, u64, Vec<ReproducerRecord>, Option<String>) {
        let mut mutator = InputMutator::new(config.seed, config.generator, seeds);
        let scratch_home = TempScratchDir::create_empty_dir("bilanx-home");
        let base_env = match &scratch_home {
            Ok(g) => untrusted_binary_env(&g.0),
            Err(e) => return (0, 0, Vec::new(), Some(e.clone())),
        };
        let ctx = EvalCtx {
            ref_cmd: &config.ref_cmd,
            target_cmd: &config.target_cmd,
            case_timeout: safe_timeout_ms(config.case_timeout_ms),
            deadline: config
                .max_seconds
                .map(|s| checked_deadline(safe_timeout_secs(s))),
            base_env,
            cmp: OutputComparator::new(config.compare),
        };
        let (mut cases, mut divs) = (0u64, 0u64);
        let (mut reproducers, mut seen_hashes) = (Vec::new(), BTreeSet::new());

        for _ in 0..config.cases {
            let input = mutator.next_input();
            let outcome = match ctx.eval(&input) {
                Ok(Some(v)) => v,
                Ok(None) => break,
                Err(e) => return (cases, divs, reproducers, Some(e)),
            };
            cases += 1;
            if let ComparisonOutcome::Diverged(initial_div) = outcome {
                divs += 1;
                match self.shrink_and_save(config, &input, initial_div, &ctx) {
                    Ok(rec) if seen_hashes.insert(rec.input_sha256.clone()) => {
                        reproducers.push(rec);
                    }
                    Ok(_) => {}
                    Err(e) => return (cases, divs, reproducers, Some(e)),
                }
                if divs as usize >= config.max_reproducers.max(1) {
                    break;
                }
            }
        }
        (cases, divs, reproducers, None)
    }

    fn shrink_and_save(
        &self,
        config: &DualRunConfig,
        input: &[u8],
        initial_div: DivergenceDetail,
        ctx: &EvalCtx<'_>,
    ) -> Result<ReproducerRecord, String> {
        let sig = initial_div.signature();
        let shrink_cap = safe_timeout_ms(config.shrink_timeout_ms);
        let shrink_budget = remaining_cap(ctx.deadline, shrink_cap).unwrap_or(Duration::ZERO);
        let shrinker = DeltaShrinker::new(config.max_shrink_steps, shrink_budget);
        let shrunk = shrinker.shrink(input, |cand| {
            matches!(ctx.eval(cand), Ok(Some(ComparisonOutcome::Diverged(d))) if d.signature() == sig)
        });
        let final_div = if shrunk.minimized == input {
            initial_div
        } else {
            match ctx.eval(&shrunk.minimized) {
                Ok(Some(ComparisonOutcome::Diverged(d))) => d,
                _ => initial_div,
            }
        };
        self.corpus.save_reproducer(
            &shrunk.minimized,
            shrunk.original_bytes,
            shrunk.steps,
            final_div.ref_exit_code,
            final_div.target_exit_code,
            &final_div.diff_summary,
        )
    }

    /// Replays all saved reproducers from the external corpus within `config.wait_ms`.
    pub fn replay(&self, config: &ReplayConfig) -> DivergenceReceipt {
        let prov = DivergenceReceipt::stamp_git_provenance(&self.project_root);
        let cmp_str = config.compare.as_str();
        let fail = |msg: &str| fail_receipt(prov.clone(), cmp_str, 0, msg);
        if let Err(e) = self.corpus.validate_store() {
            return fail(&e.to_string());
        }
        if config.wait_ms == 0 || config.case_timeout_ms == 0 {
            return fail("wait_ms or case_timeout_ms == 0 (fail-closed)");
        }
        if let Err(msg) = validate_command_pair(&config.ref_cmd, &config.target_cmd) {
            return fail(&msg);
        }
        let stored = match self.corpus.load_reproducers() {
            Ok(list) => list,
            Err(e) => return fail(&e),
        };
        if stored.is_empty() {
            return fail("corpus empty: 0 reproducers executed (fail-closed)");
        }

        let scratch_home = match TempScratchDir::create_empty_dir("bilanx-home") {
            Ok(g) => g,
            Err(e) => return fail(&e),
        };
        let ctx = EvalCtx {
            ref_cmd: &config.ref_cmd,
            target_cmd: &config.target_cmd,
            case_timeout: safe_timeout_ms(config.case_timeout_ms),
            deadline: Some(checked_deadline(safe_timeout_ms(config.wait_ms))),
            base_env: untrusted_binary_env(&scratch_home.0),
            cmp: OutputComparator::new(config.compare),
        };
        let (mut cases, mut divs, mut failing) = (0u64, 0u64, Vec::new());
        let (mut deadline_msg, mut err_note) = (None, None);

        for item in stored {
            match ctx.eval(&item.bytes) {
                Ok(None) => {
                    deadline_msg = Some(format!(
                        "replay wait_ms ({}) exceeded after {cases} cases",
                        config.wait_ms
                    ));
                    break;
                }
                Ok(Some(ComparisonOutcome::Match)) => cases += 1,
                Ok(Some(ComparisonOutcome::Diverged(div))) => {
                    cases += 1;
                    divs += 1;
                    let mut rec = item.record;
                    rec.ref_exit_code = div.ref_exit_code;
                    rec.target_exit_code = div.target_exit_code;
                    rec.diff_summary = div.diff_summary;
                    failing.push(rec);
                }
                Err(e) => {
                    err_note = Some(e);
                    break;
                }
            }
        }

        let receipt = finish_receipt(
            prov,
            cmp_str,
            0,
            cases,
            divs,
            failing,
            err_note,
            deadline_msg,
        );
        if config.write_receipt {
            let _ = receipt.write_to_store(&self.corpus);
        }
        receipt
    }
}

struct TempScratchDir(PathBuf);

impl TempScratchDir {
    fn create_empty_dir(prefix: &str) -> Result<Self, String> {
        let dir = env::temp_dir().join(format!("{prefix}-{}", id_hex(8)));
        fs::create_dir_all(&dir).map_err(|e| format!("failed to create scratch dir: {e}"))?;
        Ok(Self(dir))
    }

    fn create_with_input(input: &[u8]) -> Result<(Self, PathBuf), String> {
        let dir = env::temp_dir().join(format!("bilanx-case-{}", id_hex(8)));
        fs::create_dir_all(&dir).map_err(|e| format!("failed to create scratch dir: {e}"))?;
        let input_path = dir.join("input.bin");
        fs::write(&input_path, input).map_err(|e| {
            let _ = fs::remove_dir_all(&dir);
            format!("failed to write scratch input: {e}")
        })?;
        Ok((Self(dir), input_path))
    }
}

impl Drop for TempScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn validate_command_pair(ref_cmd: &[String], target_cmd: &[String]) -> Result<(), String> {
    for (label, cmd) in [("ref", ref_cmd), ("target", target_cmd)] {
        let Some(bin) = cmd.first().filter(|s| !s.is_empty()) else {
            return Err(format!("missing --{label}-cmd executable"));
        };
        if probe_binary(bin) != ToolLedgerState::Pass && !Path::new(bin).is_file() {
            return Err(format!("{label} binary not found: '{bin}'"));
        }
    }
    Ok(())
}

fn remaining_cap(deadline: Option<Instant>, cap: Duration) -> Option<Duration> {
    match deadline {
        Some(dl) => {
            let rem = dl.saturating_duration_since(Instant::now());
            (!rem.is_zero()).then_some(rem.min(cap))
        }
        None => Some(cap),
    }
}

struct EvalCtx<'a> {
    ref_cmd: &'a [String],
    target_cmd: &'a [String],
    case_timeout: Duration,
    deadline: Option<Instant>,
    base_env: Vec<(String, String)>,
    cmp: OutputComparator,
}

impl EvalCtx<'_> {
    fn eval(&self, input: &[u8]) -> Result<Option<ComparisonOutcome>, String> {
        let Some(t_ref) = remaining_cap(self.deadline, self.case_timeout) else {
            return Ok(None);
        };
        let uses_ph = has_placeholder(self.ref_cmd) || has_placeholder(self.target_cmd);
        let (_guard, file) = if uses_ph {
            let (g, p) = TempScratchDir::create_with_input(input)?;
            (Some(g), Some(p))
        } else {
            (None, None)
        };
        let r = invoke_one(self.ref_cmd, input, file.as_deref(), t_ref, &self.base_env)?;
        let Some(t_tgt) = remaining_cap(self.deadline, self.case_timeout) else {
            return Ok(None);
        };
        let t = invoke_one(
            self.target_cmd,
            input,
            file.as_deref(),
            t_tgt,
            &self.base_env,
        )?;
        Ok(Some(self.cmp.compare(&r, &t)))
    }
}

fn has_placeholder(cmd: &[String]) -> bool {
    cmd.iter().skip(1).any(|a| a.contains("{input}"))
}

fn invoke_one(
    cmd: &[String],
    input: &[u8],
    input_file: Option<&Path>,
    timeout: Duration,
    base_env: &[(String, String)],
) -> Result<ExecutionOutput, String> {
    let uses_ph = has_placeholder(cmd);
    let sub: Vec<String> = cmd[1..]
        .iter()
        .map(|a| match input_file {
            Some(p) if uses_ph => a.replace("{input}", &p.to_string_lossy()),
            _ => a.clone(),
        })
        .collect();
    let arg_refs: Vec<&str> = sub.iter().map(String::as_str).collect();
    let env_refs: Vec<(&str, &str)> = base_env
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let stdin = if uses_ph { None } else { Some(input) };
    let out = run_with_deadline(
        &cmd[0],
        &arg_refs,
        stdin,
        timeout,
        MAX_CAPTURE_BYTES,
        &env_refs,
    )
    .map_err(|e| e.to_string())?;
    Ok(ExecutionOutput {
        exit_code: out.exit_code,
        stdout: out.stdout,
        stderr: out.stderr,
        timed_out: out.timed_out,
    })
}

#[allow(clippy::too_many_arguments)]
fn finish_receipt(
    prov: (Option<String>, Option<String>, LedgerItem),
    compare: &str,
    seed: u64,
    cases_executed: u64,
    divergences_found: u64,
    reproducers: Vec<ReproducerRecord>,
    error_note: Option<String>,
    deadline_msg: Option<String>,
) -> DivergenceReceipt {
    let (status, ledger_state, evidence) = if let Some(err) = error_note {
        (ReceiptStatus::Error, ToolLedgerState::Fail, err)
    } else if let Some(msg) = deadline_msg {
        (ReceiptStatus::Fail, ToolLedgerState::Fail, msg)
    } else if cases_executed == 0 {
        (
            ReceiptStatus::Fail,
            ToolLedgerState::Fail,
            "cases_executed == 0 (fail-closed)".to_string(),
        )
    } else if divergences_found > 0 {
        (
            ReceiptStatus::Fail,
            ToolLedgerState::Pass,
            format!("{cases_executed} cases executed; {divergences_found} divergence(s) found"),
        )
    } else if DivergenceReceipt::provenance_failed(&prov.1, &prov.2) {
        (
            ReceiptStatus::Fail,
            ToolLedgerState::Pass,
            format!("{cases_executed} cases executed; git provenance failed (fail-closed)"),
        )
    } else {
        (
            ReceiptStatus::Pass,
            ToolLedgerState::Pass,
            format!("{cases_executed} cases executed"),
        )
    };
    DivergenceReceipt {
        schema_version: 1,
        tool: "bilanx".to_string(),
        git_commit: prov.0,
        git_tree: prov.1,
        mode: RunMode::DualBinary,
        compare: compare.to_string(),
        seed,
        cases_executed,
        divergences_found,
        status,
        reproducers,
        tool_ledger: vec![
            LedgerItem::new("dual-binary", ledger_state, evidence),
            prov.2,
        ],
    }
}

fn fail_receipt(
    prov: (Option<String>, Option<String>, LedgerItem),
    compare: &str,
    seed: u64,
    reason: &str,
) -> DivergenceReceipt {
    finish_receipt(
        prov,
        compare,
        seed,
        0,
        0,
        Vec::new(),
        None,
        Some(reason.to_string()),
    )
}
