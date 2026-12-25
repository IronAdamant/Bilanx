//! Offline, time-bounded `cargo-fuzz` / LibFuzzer adapter with crash harvesting.
//!
//! First-principles contract:
//! - Never auto-installs `cargo-fuzz` or nightly toolchains.
//! - Reports `NOT_INSTALLED` or `UNSUPPORTED_ENV` honestly in `tool_ledger[]`.
//! - Enforces offline execution (`CARGO_NET_OFFLINE=true`), `-max_total_time`,
//!   `-runs`, and externalized `-artifact_prefix=<store>/fuzz-artifacts/<target>/`.
//! - Fails closed unconditionally if `cases_executed == 0`.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::adapters::{base_env_allowlist, first_nonempty_line, safe_timeout_secs, LedgerItem};
use crate::corpus::{RegressionCorpus, ReproducerRecord};
use crate::path_guard::PathGuard;
use crate::receipt::{DivergenceReceipt, ReceiptStatus, RunMode};
use crate::velum::crypto::id_hex;
use crate::velum::os_tools::{probe_binary, run_with_deadline, ToolLedgerState};

/// Default time bound for a local fuzz campaign (30 seconds).
pub const DEFAULT_FUZZ_MAX_SECONDS: u64 = 30;
/// Default run ceiling for a local fuzz campaign (10,000 runs).
pub const DEFAULT_FUZZ_MAX_RUNS: u64 = 10_000;
/// Maximum captured LibFuzzer output bytes (2 MiB).
const MAX_OUTPUT_BYTES: usize = 2 * 1024 * 1024;

/// Configuration for running an offline bounded `cargo-fuzz` campaign.
#[derive(Debug, Clone)]
pub struct CargoFuzzConfig {
    pub project_root: PathBuf,
    pub target: String,
    pub max_seconds: u64,
    pub max_runs: u64,
    /// Optional binary override for deterministic mock-CLI integration tests.
    pub cargo_bin: Option<String>,
}

/// Out-of-process `cargo-fuzz` driver harvesting crashes into [`RegressionCorpus`].
#[derive(Debug, Clone, Copy, Default)]
pub struct CargoFuzzAdapter;

impl CargoFuzzAdapter {
    /// Executes a bounded offline fuzz campaign and stamps a Schema v1 receipt.
    pub fn run(&self, config: &CargoFuzzConfig, corpus: &RegressionCorpus) -> DivergenceReceipt {
        let (git_commit, git_tree, git_ledger) =
            DivergenceReceipt::stamp_git_provenance(&config.project_root);

        if let Err(e) = corpus.validate_store() {
            return fail_fuzz_receipt(
                git_commit,
                git_tree,
                ToolLedgerState::Fail,
                e.to_string(),
                git_ledger,
            );
        }
        if !is_valid_target_name(&config.target) {
            return fail_fuzz_receipt(
                git_commit,
                git_tree,
                ToolLedgerState::Fail,
                format!("invalid fuzz target name '{}'", config.target),
                git_ledger,
            );
        }
        if config.max_seconds == 0 || config.max_runs == 0 {
            return fail_fuzz_receipt(
                git_commit,
                git_tree,
                ToolLedgerState::Fail,
                "max_seconds == 0 or max_runs == 0 (fail-closed)".to_string(),
                git_ledger,
            );
        }

        let cargo_bin = config
            .cargo_bin
            .clone()
            .or_else(|| env::var("BILANX_CARGO_FUZZ_BIN").ok())
            .unwrap_or_else(|| "cargo".to_string());

        if probe_binary(&cargo_bin) != ToolLedgerState::Pass && !PathBuf::from(&cargo_bin).is_file()
        {
            return fail_fuzz_receipt(
                git_commit,
                git_tree,
                ToolLedgerState::NotInstalled,
                format!("cargo binary '{cargo_bin}' not found in PATH"),
                git_ledger,
            );
        }

        let base_env = base_env_allowlist();
        if let Err((state, msg)) = probe_fuzz_subcommand(&cargo_bin, &base_env) {
            return fail_fuzz_receipt(git_commit, git_tree, state, msg, git_ledger);
        }

        let artifact_guard = match TempArtifactDir::create(corpus.store_dir(), &config.target) {
            Ok(g) => g,
            Err(e) => {
                return fail_fuzz_receipt(
                    git_commit,
                    git_tree,
                    ToolLedgerState::Fail,
                    e,
                    git_ledger,
                );
            }
        };

        let fuzz_dir = config.project_root.join("fuzz");
        let max_secs = config.max_seconds;
        let max_runs = config.max_runs;
        let mut artifact_prefix = artifact_guard.path().to_string_lossy().into_owned();
        if !artifact_prefix.ends_with(['/', '\\']) {
            artifact_prefix.push(std::path::MAIN_SEPARATOR);
        }

        let owned_args = vec![
            "fuzz".to_string(),
            "run".to_string(),
            "--fuzz-dir".to_string(),
            fuzz_dir.to_string_lossy().into_owned(),
            config.target.clone(),
            "--".to_string(),
            format!("-max_total_time={max_secs}"),
            format!("-runs={max_runs}"),
            format!("-artifact_prefix={artifact_prefix}"),
        ];
        let arg_refs: Vec<&str> = owned_args.iter().map(String::as_str).collect();

        let mut env_owned = base_env;
        env_owned.push(("CARGO_NET_OFFLINE".to_string(), "true".to_string()));
        let env_refs: Vec<(&str, &str)> = env_owned
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();

        let timeout = safe_timeout_secs(max_secs.saturating_add(15));
        let run_res = run_with_deadline(
            &cargo_bin,
            &arg_refs,
            None,
            timeout,
            MAX_OUTPUT_BYTES,
            &env_refs,
        );

        let receipt = match run_res {
            Err(e) => fail_fuzz_receipt(git_commit, git_tree, e.state, e.message, git_ledger),
            Ok(out) => {
                let combined = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                let cases_executed = parse_libfuzzer_runs(&combined);
                let reproducers = harvest_artifacts(artifact_guard.path(), corpus, out.exit_code);
                let crashes = reproducers.len() as u64;
                let lower = combined.to_ascii_lowercase();

                let (status, ledger_state, evidence, divergences_found) = if out.timed_out {
                    (
                        ReceiptStatus::Fail,
                        ToolLedgerState::Fail,
                        format!("cargo-fuzz timed out after {}s", max_secs),
                        crashes,
                    )
                } else if cases_executed == 0
                    && (lower.contains("nightly")
                        || lower.contains("sanitizer")
                        || lower.contains("unsupported"))
                {
                    (
                        ReceiptStatus::Fail,
                        ToolLedgerState::UnsupportedEnv,
                        first_nonempty_line(combined.as_bytes()).unwrap_or_else(|| {
                            "cargo-fuzz unsupported in current environment".to_string()
                        }),
                        crashes,
                    )
                } else if cases_executed == 0 {
                    (
                        ReceiptStatus::Fail,
                        ToolLedgerState::Fail,
                        "cases_executed == 0 (fail-closed: zero fuzz runs executed)".to_string(),
                        crashes,
                    )
                } else if crashes > 0 || out.exit_code != 0 {
                    let div = crashes.max(1);
                    let snippet = first_nonempty_line(&out.stderr)
                        .or_else(|| first_nonempty_line(&out.stdout))
                        .unwrap_or_else(|| format!("exited {}", out.exit_code));
                    (
                        ReceiptStatus::Fail,
                        ToolLedgerState::Fail,
                        format!("{cases_executed} runs; {div} crash/divergence ({snippet})"),
                        div,
                    )
                } else if DivergenceReceipt::provenance_failed(&git_tree, &git_ledger) {
                    (
                        ReceiptStatus::Fail,
                        ToolLedgerState::Pass,
                        format!(
                            "{cases_executed} fuzz runs completed; git provenance failed (fail-closed)"
                        ),
                        0,
                    )
                } else {
                    (
                        ReceiptStatus::Pass,
                        ToolLedgerState::Pass,
                        format!("{cases_executed} fuzz runs completed with 0 crashes"),
                        0,
                    )
                };

                DivergenceReceipt {
                    schema_version: 1,
                    tool: "bilanx".to_string(),
                    git_commit,
                    git_tree,
                    mode: RunMode::CargoFuzz,
                    compare: "libfuzzer".to_string(),
                    seed: 0,
                    cases_executed,
                    divergences_found,
                    status,
                    reproducers,
                    tool_ledger: vec![
                        LedgerItem::new("cargo-fuzz", ledger_state, evidence),
                        git_ledger,
                    ],
                }
            }
        };

        let _ = receipt.write_to_store(corpus);
        receipt
    }
}

fn probe_fuzz_subcommand(
    cargo_bin: &str,
    base_env: &[(String, String)],
) -> Result<String, (ToolLedgerState, String)> {
    let env_refs: Vec<(&str, &str)> = base_env
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let out = run_with_deadline(
        cargo_bin,
        &["fuzz", "--version"],
        None,
        Duration::from_secs(5),
        8192,
        &env_refs,
    )
    .map_err(|e| (e.state, e.message))?;

    let combined = format!(
        "{} {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let lower = combined.to_ascii_lowercase();
    if out.timed_out {
        return Err((
            ToolLedgerState::Fail,
            "cargo fuzz --version timed out".to_string(),
        ));
    }
    if out.exit_code == 0 {
        if cfg!(windows) && cargo_bin == "cargo" {
            return Err((
                ToolLedgerState::UnsupportedEnv,
                "cargo-fuzz libFuzzer sanitizers are unsupported on Windows hosts".to_string(),
            ));
        }
        return Ok(
            first_nonempty_line(combined.as_bytes()).unwrap_or_else(|| "cargo-fuzz".to_string())
        );
    }
    if lower.contains("no such command")
        || lower.contains("not installed")
        || lower.contains("not found")
    {
        return Err((
            ToolLedgerState::NotInstalled,
            "cargo-fuzz not found in PATH".to_string(),
        ));
    }
    if lower.contains("nightly") || lower.contains("sanitizer") || lower.contains("unsupported") {
        return Err((
            ToolLedgerState::UnsupportedEnv,
            first_nonempty_line(combined.as_bytes())
                .unwrap_or_else(|| "cargo-fuzz unsupported environment".to_string()),
        ));
    }
    Err((
        ToolLedgerState::NotInstalled,
        first_nonempty_line(combined.as_bytes())
            .unwrap_or_else(|| format!("cargo fuzz --version exited {}", out.exit_code)),
    ))
}

/// Parses executed LibFuzzer run counts from standard `Done N runs` or `#N` lines.
pub fn parse_libfuzzer_runs(output: &str) -> u64 {
    let mut max_runs = 0u64;
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(after) = trimmed.strip_prefix("Done ") {
            if let Some(tok) = after.split_whitespace().next() {
                if let Ok(n) = tok.parse::<u64>() {
                    max_runs = max_runs.max(n);
                }
            }
        }
        if let Some(after) = trimmed.strip_prefix('#') {
            let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(n) = digits.parse::<u64>() {
                max_runs = max_runs.max(n);
            }
        }
    }
    max_runs
}

struct TempArtifactDir(PathBuf);

impl TempArtifactDir {
    fn create(store_dir: &Path, target: &str) -> Result<Self, String> {
        let dir = store_dir
            .join("fuzz-artifacts")
            .join(format!("{target}-{}", id_hex(8)));
        fs::create_dir_all(&dir).map_err(|e| format!("failed to create artifact dir: {e}"))?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempArtifactDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn harvest_artifacts(
    artifact_dir: &Path,
    corpus: &RegressionCorpus,
    exit_code: i32,
) -> Vec<ReproducerRecord> {
    let mut harvested = Vec::new();
    let Ok(rd) = fs::read_dir(artifact_dir) else {
        return harvested;
    };
    let mut files: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            fs::symlink_metadata(p)
                .ok()
                .is_some_and(|m| !PathGuard::is_symlink_or_reparse(&m) && m.is_file())
        })
        .collect();
    files.sort();

    for path in files {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let is_crash_name = name.starts_with("crash-")
            || name.starts_with("timeout-")
            || name.starts_with("oom-")
            || name.starts_with("artifact-");
        if !is_crash_name {
            continue;
        }
        if let Ok(bytes) = PathGuard::read_regular_file_no_symlinks(&path, "fuzz artifact", None) {
            if let Ok(rec) = corpus.save_reproducer(
                &bytes,
                bytes.len(),
                0,
                0,
                exit_code,
                &format!("cargo-fuzz artifact '{name}' ({} bytes)", bytes.len()),
            ) {
                harvested.push(rec);
            }
        }
    }
    harvested
}

fn is_valid_target_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn fail_fuzz_receipt(
    git_commit: Option<String>,
    git_tree: Option<String>,
    state: ToolLedgerState,
    evidence: String,
    git_ledger: LedgerItem,
) -> DivergenceReceipt {
    DivergenceReceipt {
        schema_version: 1,
        tool: "bilanx".to_string(),
        git_commit,
        git_tree,
        mode: RunMode::CargoFuzz,
        compare: "libfuzzer".to_string(),
        seed: 0,
        cases_executed: 0,
        divergences_found: 0,
        status: ReceiptStatus::Fail,
        reproducers: Vec::new(),
        tool_ledger: vec![LedgerItem::new("cargo-fuzz", state, evidence), git_ledger],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_libfuzzer_run_counts() {
        let sample = "#2\tINITED cov: 12\n#1024\tPULSE\nDone 1024 runs in 1 second(s)\n";
        assert_eq!(parse_libfuzzer_runs(sample), 1024);
        assert_eq!(parse_libfuzzer_runs("no runs reported"), 0);
    }
}
