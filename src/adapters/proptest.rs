//! Out-of-process `proptest` workspace runner with deterministic seed propagation
//! and fail-closed zero-case enforcement.
//!
//! First-principles contract: Bilanx never embeds `proptest` as a crate dependency
//! and never silently installs Rust toolchains. It drives the workspace's own
//! `cargo test` out-of-process under a hard deadline, extracts executed test/case
//! counts, and fails closed if `cases_executed == 0`.

use std::env;
use std::path::PathBuf;

use crate::adapters::{base_env_allowlist, first_nonempty_line, safe_timeout_secs, LedgerItem};
use crate::corpus::RegressionCorpus;
use crate::receipt::{DivergenceReceipt, ReceiptStatus, RunMode};
use crate::velum::os_tools::{probe_binary, run_with_deadline, ToolLedgerState};

/// Default timeout for workspace `proptest` execution (60 seconds).
pub const DEFAULT_PROPTEST_TIMEOUT_SECS: u64 = 60;
/// Maximum combined output captured from `cargo test` (2 MiB).
const MAX_OUTPUT_BYTES: usize = 2 * 1024 * 1024;

/// Configuration for running workspace property tests (`bilanx proptest`).
#[derive(Debug, Clone)]
pub struct ProptestConfig {
    pub project_root: PathBuf,
    pub seed: u64,
    pub filter: Option<String>,
    pub timeout_secs: u64,
    /// Optional binary override (used by deterministic mock-CLI tests).
    pub cargo_bin: Option<String>,
}

/// Out-of-process `proptest` driver backed by `velum::os_tools::run_with_deadline`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ProptestAdapter;

impl ProptestAdapter {
    /// Executes workspace property tests out-of-process and emits a Schema v1 receipt.
    pub fn run(&self, config: &ProptestConfig, corpus: &RegressionCorpus) -> DivergenceReceipt {
        let (git_commit, git_tree, git_ledger) =
            DivergenceReceipt::stamp_git_provenance(&config.project_root);

        if let Err(e) = corpus.validate_store() {
            return DivergenceReceipt {
                schema_version: 1,
                tool: "bilanx".to_string(),
                git_commit,
                git_tree,
                mode: RunMode::Proptest,
                compare: "proptest".to_string(),
                seed: config.seed,
                cases_executed: 0,
                divergences_found: 0,
                status: ReceiptStatus::Fail,
                reproducers: Vec::new(),
                tool_ledger: vec![
                    LedgerItem::new("proptest", ToolLedgerState::Fail, e.to_string()),
                    git_ledger,
                ],
            };
        }

        if config.timeout_secs == 0 {
            return DivergenceReceipt {
                schema_version: 1,
                tool: "bilanx".to_string(),
                git_commit,
                git_tree,
                mode: RunMode::Proptest,
                compare: "proptest".to_string(),
                seed: config.seed,
                cases_executed: 0,
                divergences_found: 0,
                status: ReceiptStatus::Fail,
                reproducers: Vec::new(),
                tool_ledger: vec![
                    LedgerItem::new(
                        "proptest",
                        ToolLedgerState::Fail,
                        "timeout_secs == 0 (fail-closed)",
                    ),
                    git_ledger,
                ],
            };
        }

        let cargo_bin = config
            .cargo_bin
            .clone()
            .or_else(|| env::var("BILANX_CARGO_BIN").ok())
            .unwrap_or_else(|| "cargo".to_string());

        if probe_binary(&cargo_bin) != ToolLedgerState::Pass && !PathBuf::from(&cargo_bin).is_file()
        {
            return DivergenceReceipt {
                schema_version: 1,
                tool: "bilanx".to_string(),
                git_commit,
                git_tree,
                mode: RunMode::Proptest,
                compare: "proptest".to_string(),
                seed: config.seed,
                cases_executed: 0,
                divergences_found: 0,
                status: ReceiptStatus::Fail,
                reproducers: Vec::new(),
                tool_ledger: vec![
                    LedgerItem::new(
                        "proptest",
                        ToolLedgerState::NotInstalled,
                        format!("cargo binary '{cargo_bin}' not found"),
                    ),
                    git_ledger,
                ],
            };
        }

        let manifest = config.project_root.join("Cargo.toml");
        if !manifest.is_file() {
            return DivergenceReceipt {
                schema_version: 1,
                tool: "bilanx".to_string(),
                git_commit,
                git_tree,
                mode: RunMode::Proptest,
                compare: "proptest".to_string(),
                seed: config.seed,
                cases_executed: 0,
                divergences_found: 0,
                status: ReceiptStatus::Fail,
                reproducers: Vec::new(),
                tool_ledger: vec![
                    LedgerItem::new(
                        "proptest",
                        ToolLedgerState::Fail,
                        format!("Cargo.toml not found at '{}'", manifest.display()),
                    ),
                    git_ledger,
                ],
            };
        }

        let sanitized_filter = match config.filter.as_deref().map(str::trim) {
            Some("") | None => None,
            Some(f) if f.starts_with('-') || f.contains('\0') => {
                return DivergenceReceipt {
                    schema_version: 1,
                    tool: "bilanx".to_string(),
                    git_commit,
                    git_tree,
                    mode: RunMode::Proptest,
                    compare: "proptest".to_string(),
                    seed: config.seed,
                    cases_executed: 0,
                    divergences_found: 0,
                    status: ReceiptStatus::Fail,
                    reproducers: Vec::new(),
                    tool_ledger: vec![
                        LedgerItem::new(
                            "proptest",
                            ToolLedgerState::Fail,
                            format!(
                                "invalid proptest filter '{f}': must not start with '-' or contain NUL"
                            ),
                        ),
                        git_ledger,
                    ],
                };
            }
            Some(f) => Some(f.to_string()),
        };

        let manifest_str = manifest.to_string_lossy().into_owned();
        let mut owned_args = vec![
            "test".to_string(),
            "--manifest-path".to_string(),
            manifest_str,
        ];
        if config.project_root.join("Cargo.lock").is_file() {
            owned_args.push("--offline".to_string());
        }
        owned_args.push("--".to_string());
        if let Some(filter) = sanitized_filter {
            owned_args.push(filter);
        }
        owned_args.push("--nocapture".to_string());

        let arg_refs: Vec<&str> = owned_args.iter().map(String::as_str).collect();
        let mut env_owned = base_env_allowlist();
        env_owned.push(("PROPTEST_SEED".to_string(), format!("{:016x}", config.seed)));
        env_owned.push(("BILANX_PROPTEST_SEED".to_string(), config.seed.to_string()));
        let env_refs: Vec<(&str, &str)> = env_owned
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();

        let timeout = safe_timeout_secs(config.timeout_secs);
        let outcome = run_with_deadline(
            &cargo_bin,
            &arg_refs,
            None,
            timeout,
            MAX_OUTPUT_BYTES,
            &env_refs,
        );

        let receipt = match outcome {
            Err(e) => DivergenceReceipt {
                schema_version: 1,
                tool: "bilanx".to_string(),
                git_commit,
                git_tree,
                mode: RunMode::Proptest,
                compare: "proptest".to_string(),
                seed: config.seed,
                cases_executed: 0,
                divergences_found: 0,
                status: ReceiptStatus::Fail,
                reproducers: Vec::new(),
                tool_ledger: vec![LedgerItem::new("proptest", e.state, e.message), git_ledger],
            },
            Ok(out) => {
                let combined = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                let (cases_executed, failed_count) = parse_proptest_counts(&combined);
                let mut reproducers = Vec::new();
                if let Some(minimal) = extract_minimal_failing_input(&combined) {
                    if let Ok(rec) = corpus.save_reproducer(
                        minimal.as_bytes(),
                        minimal.len(),
                        0,
                        0,
                        out.exit_code,
                        &format!("proptest minimal failing input: {minimal}"),
                    ) {
                        reproducers.push(rec);
                    }
                }
                let divergences_found = if failed_count > 0 {
                    failed_count
                } else if !out.timed_out && out.exit_code != 0 && cases_executed > 0 {
                    1
                } else {
                    0
                };

                let (status, ledger_state, evidence) = if out.timed_out {
                    (
                        ReceiptStatus::Fail,
                        ToolLedgerState::Fail,
                        format!("proptest timed out after {}s", config.timeout_secs),
                    )
                } else if cases_executed == 0 {
                    (
                        ReceiptStatus::Fail,
                        ToolLedgerState::Fail,
                        "cases_executed == 0 (fail-closed: no property tests matched/ran)"
                            .to_string(),
                    )
                } else if out.exit_code != 0 || divergences_found > 0 {
                    let snippet = first_nonempty_line(&out.stderr)
                        .or_else(|| first_nonempty_line(&out.stdout))
                        .unwrap_or_else(|| format!("exited {}", out.exit_code));
                    (
                        ReceiptStatus::Fail,
                        ToolLedgerState::Fail,
                        format!("{cases_executed} cases; {divergences_found} failed ({snippet})"),
                    )
                } else if DivergenceReceipt::provenance_failed(&git_tree, &git_ledger) {
                    (
                        ReceiptStatus::Fail,
                        ToolLedgerState::Pass,
                        format!(
                            "{cases_executed} cases passed (seed={}); git provenance failed (fail-closed)",
                            config.seed
                        ),
                    )
                } else {
                    (
                        ReceiptStatus::Pass,
                        ToolLedgerState::Pass,
                        format!("{cases_executed} cases passed (seed={})", config.seed),
                    )
                };

                DivergenceReceipt {
                    schema_version: 1,
                    tool: "bilanx".to_string(),
                    git_commit,
                    git_tree,
                    mode: RunMode::Proptest,
                    compare: "proptest".to_string(),
                    seed: config.seed,
                    cases_executed,
                    divergences_found,
                    status,
                    reproducers,
                    tool_ledger: vec![
                        LedgerItem::new("proptest", ledger_state, evidence),
                        git_ledger,
                    ],
                }
            }
        };

        let _ = receipt.write_to_store(corpus);
        receipt
    }
}

/// Parses executed and failed counts from `cargo test` and `proptest` output lines.
pub fn parse_proptest_counts(output: &str) -> (u64, u64) {
    let mut libtest_passed = 0u64;
    let mut libtest_failed = 0u64;
    let mut explicit_cases = 0u64;

    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(after) = trimmed.strip_prefix("test result:") {
            let mut prev_num: Option<u64> = None;
            for tok in after.split_whitespace() {
                let clean = tok.trim_end_matches([';', '.', ',']);
                if let Ok(n) = clean.parse::<u64>() {
                    prev_num = Some(n);
                } else {
                    if clean == "passed" {
                        if let Some(n) = prev_num {
                            libtest_passed = libtest_passed.saturating_add(n);
                        }
                    } else if clean == "failed" {
                        if let Some(n) = prev_num {
                            libtest_failed = libtest_failed.saturating_add(n);
                        }
                    }
                    prev_num = None;
                }
            }
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.contains("proptest") && lower.contains("cases") {
            let tokens: Vec<&str> = lower.split_whitespace().collect();
            for win in tokens.windows(2) {
                if win[1].starts_with("case") {
                    if let Ok(n) = win[0]
                        .trim_matches(|c: char| !c.is_ascii_digit())
                        .parse::<u64>()
                    {
                        explicit_cases = explicit_cases.saturating_add(n);
                    }
                }
            }
        }
    }

    let total = explicit_cases.max(libtest_passed.saturating_add(libtest_failed));
    (total, libtest_failed)
}

fn extract_minimal_failing_input(output: &str) -> Option<String> {
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("minimal failing input:") {
            let cleaned = rest.trim();
            if !cleaned.is_empty() {
                return Some(cleaned.to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cargo_test_and_proptest_case_counts() {
        let out = "running 3 tests\ntest result: ok. 2 passed; 1 failed; 0 ignored;\nproptest: executed 512 cases\n";
        assert_eq!(parse_proptest_counts(out), (512, 1));
        assert_eq!(
            parse_proptest_counts("test result: ok. 0 passed; 0 failed; 0 ignored;"),
            (0, 0)
        );
    }
}
