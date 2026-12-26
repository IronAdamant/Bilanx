//! Pure-`std` CLI argument parser and command dispatcher for `bilanx`.
//!
//! Exit code contract:
//! - `0`: pass / ready / promoted / help or version displayed.
//! - `1`: divergence found, `cases_executed == 0` (fail-closed), timeout, missing
//!   runner, `$HOME`/root refusal, or promote collision/not-found.
//! - `2`: CLI usage error (unknown flag, missing required option, invalid value).

use std::collections::BTreeMap;
use std::env;
use std::path::PathBuf;

use crate::adapters::cargo_fuzz::{
    CargoFuzzAdapter, CargoFuzzConfig, DEFAULT_FUZZ_MAX_RUNS, DEFAULT_FUZZ_MAX_SECONDS,
};
use crate::adapters::proptest::{ProptestAdapter, ProptestConfig, DEFAULT_PROPTEST_TIMEOUT_SECS};
use crate::compare::CompareMode;
use crate::corpus::RegressionCorpus;
use crate::dual_runner::{
    split_command_argv, DualBinaryRunner, DualRunConfig, ReplayConfig, DEFAULT_CASE_TIMEOUT_MS,
    DEFAULT_MAX_REPRODUCERS, DEFAULT_REPLAY_WAIT_MS,
};
use crate::mutator::{GeneratorMode, InputMutator};
use crate::ready::{resolve_project_root, ReadyProbe};
use crate::receipt::DivergenceReceipt;
use crate::shrinker::{DEFAULT_MAX_SHRINK_STEPS, DEFAULT_SHRINK_TIMEOUT_MS};
use crate::velum::json::JsonValue;

const USAGE: &str = "\
bilanx - Standalone pure-std differential equivalence & property/fuzz oracle

USAGE:
  bilanx <SUBCOMMAND> [OPTIONS]

SUBCOMMANDS:
  ready      Probe corpus HealthState (5-state) and runner tool_ledger (5-state)
  run        Run dual-binary differential campaign (--ref-cmd vs --target-cmd)
  replay     Replay saved regression corpus against current compiled binary
  proptest   Run workspace property tests out-of-process with deterministic seed
  fuzz       Run offline time-bounded cargo-fuzz campaign
  promote    Copy a single minimized reproducer into tests/corpus/ (CLI-only)

GLOBAL FLAGS:
  -h, --help                 Print usage and exit 0
  -V, --version              Print version and exit 0
  --project-root <DIR>       Target repository root (refuses $HOME/root by default)
  --allow-home-root          Explicitly permit $HOME or filesystem root
  --store-dir <DIR>          Override externalized store dir (or BILANX_STORE_DIR)
  --verbose                  Emit full untruncated JSON output
  --json                     Emit machine-readable Schema v1 JSON
";

/// Captures CLI execution results `(exit_code, stdout, stderr)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliOutput {
    pub exit_code: u8,
    pub stdout: String,
    pub stderr: String,
}

impl CliOutput {
    fn ok(stdout: String) -> Self {
        Self {
            exit_code: 0,
            stdout,
            stderr: String::new(),
        }
    }

    fn fail(stdout: String, stderr: String) -> Self {
        Self {
            exit_code: 1,
            stdout,
            stderr,
        }
    }

    fn usage(msg: impl Into<String>) -> Self {
        Self {
            exit_code: 2,
            stdout: String::new(),
            stderr: format!("error: {}\n", msg.into()),
        }
    }
}

/// Parses and dispatches `bilanx` CLI subcommands.
#[derive(Debug, Clone, Copy, Default)]
pub struct CliRunner;

impl CliRunner {
    /// Runs using `std::env::args()`, writes stdout/stderr, and returns the exit code.
    pub fn run_env(&self) -> u8 {
        let args: Vec<String> = env::args().skip(1).collect();
        let out = self.run_args(&args);
        if !out.stdout.is_empty() {
            print!("{}", out.stdout);
        }
        if !out.stderr.is_empty() {
            eprint!("{}", out.stderr);
        }
        out.exit_code
    }

    /// Executes `bilanx` with explicit argv tokens (excluding binary name).
    pub fn run_args(&self, args: &[String]) -> CliOutput {
        let Some(first) = args.first() else {
            return CliOutput::ok(USAGE.to_string());
        };
        match first.as_str() {
            "-h" | "--help" | "help" => CliOutput::ok(USAGE.to_string()),
            "-V" | "--version" => CliOutput::ok(format!("bilanx {}\n", env!("CARGO_PKG_VERSION"))),
            "ready" => self.cmd_ready(&args[1..]),
            "run" => self.cmd_run(&args[1..]),
            "replay" => self.cmd_replay(&args[1..]),
            "proptest" => self.cmd_proptest(&args[1..]),
            "fuzz" => self.cmd_fuzz(&args[1..]),
            "promote" => self.cmd_promote(&args[1..]),
            other => CliOutput::usage(format!("unknown subcommand '{other}'")),
        }
    }

    fn cmd_ready(&self, args: &[String]) -> CliOutput {
        let parsed = match ParsedFlags::parse(args, &[]) {
            Ok(Some(p)) => p,
            Ok(None) => return CliOutput::ok(USAGE.to_string()),
            Err(e) => return CliOutput::usage(e),
        };
        match ReadyProbe.probe(
            parsed.project_root.as_deref(),
            parsed.allow_home_root,
            parsed.store_dir.as_deref(),
        ) {
            Ok(report) => {
                let text = if parsed.json {
                    format!("{}\n", report.to_json_shaped(parsed.verbose).serialized)
                } else {
                    format!("{}\n", report.to_human_line())
                };
                if report.envelope.ready {
                    CliOutput::ok(text)
                } else {
                    CliOutput::fail(text, String::new())
                }
            }
            Err(e) => {
                if parsed.json {
                    let msg = e.to_string();
                    let mut env = crate::velum::health::ReadyEnvelope::new(
                        "bilanx",
                        env!("CARGO_PKG_VERSION"),
                        crate::velum::health::HealthState::Error,
                        msg.clone(),
                    )
                    .with_state("error")
                    .to_json();
                    env.set_key("schema_version", JsonValue::Int(1));
                    env.set_key("error", JsonValue::Str(msg));
                    CliOutput::fail(
                        format!("{}\n", env.to_json_string()),
                        format!("error: {e}\n"),
                    )
                } else {
                    CliOutput::fail(String::new(), format!("error: {e}\n"))
                }
            }
        }
    }

    fn cmd_run(&self, args: &[String]) -> CliOutput {
        const ALLOWED: &[&str] = &[
            "--ref-cmd",
            "--target-cmd",
            "--compare",
            "--generator",
            "--cases",
            "--seed",
            "--corpus-dir",
            "--case-timeout-ms",
            "--max-seconds",
            "--max-shrink-steps",
            "--shrink-timeout-ms",
        ];
        let parsed = match ParsedFlags::parse(args, ALLOWED) {
            Ok(Some(p)) => p,
            Ok(None) => return CliOutput::ok(USAGE.to_string()),
            Err(e) => return CliOutput::usage(e),
        };
        let (ref_cmd, target_cmd, compare) = match parse_dual_common(&parsed) {
            Ok(v) => v,
            Err(e) => return CliOutput::usage(e),
        };
        let generator = match parsed.get("--generator") {
            Some(v) => match GeneratorMode::parse(v) {
                Ok(g) => g,
                Err(e) => return CliOutput::usage(e),
            },
            None => GeneratorMode::Bytes,
        };
        let cases = match parsed.opt_u64("--cases", 100) {
            Ok(v) => v,
            Err(e) => return CliOutput::usage(e),
        };
        let seed = match parsed.get("--seed") {
            Some(v) => match parse_seed(v) {
                Ok(n) => n,
                Err(e) => return CliOutput::usage(e),
            },
            None => InputMutator::generate_default_seed(),
        };
        let case_timeout_ms = match parsed.opt_u64("--case-timeout-ms", DEFAULT_CASE_TIMEOUT_MS) {
            Ok(v) => v,
            Err(e) => return CliOutput::usage(e),
        };
        let max_seconds = match parsed.get("--max-seconds") {
            Some(v) => match parse_u64("--max-seconds", v) {
                Ok(n) => Some(n),
                Err(e) => return CliOutput::usage(e),
            },
            None => None,
        };
        let max_shrink_steps =
            match parsed.opt_u64("--max-shrink-steps", DEFAULT_MAX_SHRINK_STEPS as u64) {
                Ok(v) => v as usize,
                Err(e) => return CliOutput::usage(e),
            };
        let shrink_timeout_ms =
            match parsed.opt_u64("--shrink-timeout-ms", DEFAULT_SHRINK_TIMEOUT_MS) {
                Ok(v) => v,
                Err(e) => return CliOutput::usage(e),
            };

        let (root, corpus) = match parsed.resolve_root_and_corpus() {
            Ok(v) => v,
            Err(out) => return out,
        };
        let receipt = DualBinaryRunner::new(root, corpus).run(&DualRunConfig {
            ref_cmd,
            target_cmd,
            compare,
            generator,
            cases,
            seed,
            corpus_dir: parsed.get("--corpus-dir").map(PathBuf::from),
            case_timeout_ms,
            max_seconds,
            max_shrink_steps,
            shrink_timeout_ms,
            max_reproducers: DEFAULT_MAX_REPRODUCERS,
        });
        format_receipt_output(&receipt, parsed.json, parsed.verbose)
    }

    fn cmd_replay(&self, args: &[String]) -> CliOutput {
        const ALLOWED: &[&str] = &[
            "--ref-cmd",
            "--target-cmd",
            "--compare",
            "--wait-ms",
            "--case-timeout-ms",
        ];
        let parsed = match ParsedFlags::parse(args, ALLOWED) {
            Ok(Some(p)) => p,
            Ok(None) => return CliOutput::ok(USAGE.to_string()),
            Err(e) => return CliOutput::usage(e),
        };
        let (ref_cmd, target_cmd, compare) = match parse_dual_common(&parsed) {
            Ok(v) => v,
            Err(e) => return CliOutput::usage(e),
        };
        let wait_ms = match parsed.opt_u64("--wait-ms", DEFAULT_REPLAY_WAIT_MS) {
            Ok(v) => v,
            Err(e) => return CliOutput::usage(e),
        };
        let case_timeout_ms = match parsed.opt_u64("--case-timeout-ms", DEFAULT_CASE_TIMEOUT_MS) {
            Ok(v) => v,
            Err(e) => return CliOutput::usage(e),
        };
        let (root, corpus) = match parsed.resolve_root_and_corpus() {
            Ok(v) => v,
            Err(out) => return out,
        };
        let receipt = DualBinaryRunner::new(root, corpus).replay(&ReplayConfig {
            ref_cmd,
            target_cmd,
            compare,
            wait_ms,
            case_timeout_ms,
            write_receipt: true,
        });
        format_receipt_output(&receipt, parsed.json, parsed.verbose)
    }

    fn cmd_proptest(&self, args: &[String]) -> CliOutput {
        const ALLOWED: &[&str] = &["--seed", "--filter", "--timeout-secs"];
        let parsed = match ParsedFlags::parse(args, ALLOWED) {
            Ok(Some(p)) => p,
            Ok(None) => return CliOutput::ok(USAGE.to_string()),
            Err(e) => return CliOutput::usage(e),
        };
        let seed = match parsed.get("--seed") {
            Some(v) => match parse_seed(v) {
                Ok(n) => n,
                Err(e) => return CliOutput::usage(e),
            },
            None => InputMutator::generate_default_seed(),
        };
        let timeout_secs = match parsed.opt_u64("--timeout-secs", DEFAULT_PROPTEST_TIMEOUT_SECS) {
            Ok(v) => v,
            Err(e) => return CliOutput::usage(e),
        };
        let (root, corpus) = match parsed.resolve_root_and_corpus() {
            Ok(v) => v,
            Err(out) => return out,
        };
        let receipt = ProptestAdapter.run(
            &ProptestConfig {
                project_root: root,
                seed,
                filter: parsed.get("--filter").map(str::to_string),
                timeout_secs,
                cargo_bin: None,
            },
            &corpus,
        );
        format_receipt_output(&receipt, parsed.json, parsed.verbose)
    }

    fn cmd_fuzz(&self, args: &[String]) -> CliOutput {
        const ALLOWED: &[&str] = &["--target", "--max-seconds", "--max-runs"];
        let parsed = match ParsedFlags::parse(args, ALLOWED) {
            Ok(Some(p)) => p,
            Ok(None) => return CliOutput::ok(USAGE.to_string()),
            Err(e) => return CliOutput::usage(e),
        };
        let Some(target) = parsed.get("--target").map(str::to_string) else {
            return CliOutput::usage("missing required flag --target");
        };
        let max_seconds = match parsed.opt_u64("--max-seconds", DEFAULT_FUZZ_MAX_SECONDS) {
            Ok(v) => v,
            Err(e) => return CliOutput::usage(e),
        };
        let max_runs = match parsed.opt_u64("--max-runs", DEFAULT_FUZZ_MAX_RUNS) {
            Ok(v) => v,
            Err(e) => return CliOutput::usage(e),
        };
        let (root, corpus) = match parsed.resolve_root_and_corpus() {
            Ok(v) => v,
            Err(out) => return out,
        };
        let receipt = CargoFuzzAdapter.run(
            &CargoFuzzConfig {
                project_root: root,
                target,
                max_seconds,
                max_runs,
                cargo_bin: None,
            },
            &corpus,
        );
        format_receipt_output(&receipt, parsed.json, parsed.verbose)
    }

    fn cmd_promote(&self, args: &[String]) -> CliOutput {
        const ALLOWED: &[&str] = &["--id", "--dest"];
        let parsed = match ParsedFlags::parse(args, ALLOWED) {
            Ok(Some(p)) => p,
            Ok(None) => return CliOutput::ok(USAGE.to_string()),
            Err(e) => return CliOutput::usage(e),
        };
        let Some(id) = parsed.get("--id").map(str::to_string) else {
            return CliOutput::usage("missing required flag --id");
        };
        let dest = PathBuf::from(parsed.get("--dest").unwrap_or("tests/corpus"));
        let (root, corpus) = match parsed.resolve_root_and_corpus() {
            Ok(v) => v,
            Err(out) => return out,
        };
        match corpus.promote(&id, &root, &dest) {
            Ok(path) => {
                if parsed.json {
                    let obj = JsonValue::object(vec![
                        ("schema_version", JsonValue::Int(1)),
                        ("tool", JsonValue::Str("bilanx".to_string())),
                        ("promoted", JsonValue::Bool(true)),
                        ("id", JsonValue::Str(id)),
                        ("path", JsonValue::Str(path.to_string_lossy().into_owned())),
                    ]);
                    CliOutput::ok(format!("{}\n", obj.to_json_string()))
                } else {
                    CliOutput::ok(format!("promoted {id} -> {}\n", path.display()))
                }
            }
            Err(e) => CliOutput::fail(String::new(), format!("error: {e}\n")),
        }
    }
}

#[derive(Default)]
struct ParsedFlags {
    project_root: Option<PathBuf>,
    allow_home_root: bool,
    store_dir: Option<PathBuf>,
    verbose: bool,
    json: bool,
    values: BTreeMap<String, String>,
}

impl ParsedFlags {
    /// Parses common + subcommand value flags. Returns `Ok(None)` when `-h`/`--help` is seen.
    fn parse(args: &[String], allowed_value_flags: &[&str]) -> Result<Option<Self>, String> {
        let mut out = Self::default();
        let mut i = 0;
        while i < args.len() {
            let tok = args[i].as_str();
            match tok {
                "-h" | "--help" => return Ok(None),
                "--allow-home-root" => {
                    out.allow_home_root = true;
                    i += 1;
                }
                "--verbose" => {
                    out.verbose = true;
                    i += 1;
                }
                "--json" => {
                    out.json = true;
                    i += 1;
                }
                _ => {
                    let (flag, val) = take_flag_value(args, &mut i)?;
                    match flag {
                        "--project-root" => out.project_root = Some(PathBuf::from(val)),
                        "--store-dir" => out.store_dir = Some(PathBuf::from(val)),
                        f if allowed_value_flags.contains(&f) => {
                            out.values.insert(f.to_string(), val);
                        }
                        other => return Err(format!("unknown flag '{other}'")),
                    }
                }
            }
        }
        Ok(Some(out))
    }

    fn get(&self, flag: &str) -> Option<&str> {
        self.values.get(flag).map(String::as_str)
    }

    fn opt_u64(&self, flag: &str, default: u64) -> Result<u64, String> {
        match self.get(flag) {
            Some(v) => parse_u64(flag, v),
            None => Ok(default),
        }
    }

    fn resolve_root_and_corpus(&self) -> Result<(PathBuf, RegressionCorpus), CliOutput> {
        let root = resolve_project_root(self.project_root.as_deref(), self.allow_home_root)
            .map_err(|e| CliOutput::fail(String::new(), format!("error: {e}\n")))?;
        let store = RegressionCorpus::resolve_store_dir_checked(&root, self.store_dir.as_deref())
            .map_err(|e| CliOutput::fail(String::new(), format!("error: {e}\n")))?;
        Ok((root, RegressionCorpus::new(store)))
    }
}

fn take_flag_value<'a>(args: &'a [String], idx: &mut usize) -> Result<(&'a str, String), String> {
    let tok = args[*idx].as_str();
    if let Some((flag, val)) = tok.split_once('=') {
        *idx += 1;
        return Ok((flag, val.to_string()));
    }
    if *idx + 1 >= args.len() {
        return Err(format!("missing value for {tok}"));
    }
    let val = args[*idx + 1].clone();
    *idx += 2;
    Ok((tok, val))
}

fn parse_dual_common(p: &ParsedFlags) -> Result<(Vec<String>, Vec<String>, CompareMode), String> {
    let ref_raw = p
        .get("--ref-cmd")
        .ok_or_else(|| "missing required flag --ref-cmd".to_string())?;
    let tgt_raw = p
        .get("--target-cmd")
        .ok_or_else(|| "missing required flag --target-cmd".to_string())?;
    let ref_cmd = split_command_argv(ref_raw).map_err(|e| format!("invalid --ref-cmd: {e}"))?;
    let tgt_cmd = split_command_argv(tgt_raw).map_err(|e| format!("invalid --target-cmd: {e}"))?;
    let compare = match p.get("--compare") {
        Some(v) => CompareMode::parse(v)?,
        None => CompareMode::Bytes,
    };
    Ok((ref_cmd, tgt_cmd, compare))
}

fn parse_u64(flag: &str, raw: &str) -> Result<u64, String> {
    raw.trim()
        .parse::<u64>()
        .map_err(|_| format!("invalid integer for {flag}: '{raw}'"))
}

fn parse_seed(raw: &str) -> Result<u64, String> {
    let val = parse_u64("--seed", raw)?;
    if val > i64::MAX as u64 {
        return Err(format!(
            "--seed must be <= {} (i64::MAX) for lossless JSON receipts",
            i64::MAX
        ));
    }
    Ok(val)
}

fn format_receipt_output(receipt: &DivergenceReceipt, json: bool, verbose: bool) -> CliOutput {
    let text = if json {
        format!("{}\n", receipt.to_json_shaped(verbose).serialized)
    } else {
        format!(
            "bilanx {}: status={} cases={} divergences={} seed={}\n",
            receipt.mode.as_str(),
            receipt.status.as_str(),
            receipt.cases_executed,
            receipt.divergences_found,
            receipt.seed
        )
    };
    if receipt.is_pass() {
        CliOutput::ok(text)
    } else {
        CliOutput::fail(text, String::new())
    }
}
