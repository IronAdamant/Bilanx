//! External runner probing and 5-state `ToolLedgerState` reporting.
//!
//! First-principles contract: optional external runners (`cargo-fuzz`, `proptest`,
//! `git`) are NEVER silently installed and NEVER report false-green `PASS` when
//! missing or unsupported. Every probe returns an unambiguous 5-state
//! [`ToolLedgerState`] serialized in uppercase (`PASS | FAIL | NOT_INSTALLED |
//! UNSUPPORTED_ENV | NOT_RUN`).

pub mod cargo_fuzz;
pub mod proptest;

use std::env;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::git_exec::TrustedGit;
use crate::velum::json::JsonValue;
use crate::velum::os_tools::{probe_binary, run_with_deadline, ToolLedgerState};

/// Maximum timeout duration (1 year) guaranteed never to overflow `Instant::now() + d`.
pub const MAX_SAFE_TIMEOUT_SECS: u64 = 86_400 * 365;
/// Maximum timeout in milliseconds matching [`MAX_SAFE_TIMEOUT_SECS`].
pub const MAX_SAFE_TIMEOUT_MS: u64 = MAX_SAFE_TIMEOUT_SECS * 1_000;

/// Clamps user-supplied seconds to a safe `Duration` that never overflows `Instant`.
pub fn safe_timeout_secs(secs: u64) -> Duration {
    Duration::from_secs(secs.min(MAX_SAFE_TIMEOUT_SECS))
}

/// Clamps user-supplied milliseconds to a safe `Duration` that never overflows `Instant`.
pub fn safe_timeout_ms(ms: u64) -> Duration {
    Duration::from_millis(ms.min(MAX_SAFE_TIMEOUT_MS))
}

/// Computes a checked future `Instant` without panicking on extreme durations.
pub fn checked_deadline(dur: Duration) -> Instant {
    let clamped = dur.min(Duration::from_secs(MAX_SAFE_TIMEOUT_SECS));
    Instant::now()
        .checked_add(clamped)
        .unwrap_or_else(Instant::now)
}

/// Structured `tool_ledger[]` entry matching Schema v1 (`tool`, `status`, `evidence`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerItem {
    pub tool: String,
    pub status: ToolLedgerState,
    pub evidence: String,
}

impl LedgerItem {
    /// Creates a new ledger entry with explicit 5-state status and evidence string.
    pub fn new(
        tool: impl Into<String>,
        status: ToolLedgerState,
        evidence: impl Into<String>,
    ) -> Self {
        Self {
            tool: tool.into(),
            status,
            evidence: evidence.into(),
        }
    }

    /// Maps Velum's [`ToolLedgerState`] to canonical uppercase wire tokens.
    pub fn status_upper(state: ToolLedgerState) -> &'static str {
        match state {
            ToolLedgerState::Pass => "PASS",
            ToolLedgerState::Fail => "FAIL",
            ToolLedgerState::NotInstalled => "NOT_INSTALLED",
            ToolLedgerState::UnsupportedEnv => "UNSUPPORTED_ENV",
            ToolLedgerState::NotRun => "NOT_RUN",
        }
    }

    /// Serializes this entry to canonical Schema v1 JSON.
    pub fn to_json(&self) -> JsonValue {
        JsonValue::object(vec![
            ("tool", JsonValue::Str(self.tool.clone())),
            (
                "status",
                JsonValue::Str(Self::status_upper(self.status).to_string()),
            ),
            ("evidence", JsonValue::Str(self.evidence.clone())),
        ])
    }
}

/// Collects a minimal, non-secret baseline environment allowlist so child tools
/// (`cargo`, `git`, compiled binaries) locate temp dirs and toolchains cleanly
/// under `velum::os_tools::run_with_deadline`'s cleared environment.
pub fn base_env_allowlist() -> Vec<(String, String)> {
    const SAFE_KEYS: &[&str] = &[
        "HOME",
        "USERPROFILE",
        "HOMEDRIVE",
        "HOMEPATH",
        "CARGO_HOME",
        "RUSTUP_HOME",
        "TEMP",
        "TMP",
        "TMPDIR",
        "PATHEXT",
        "COMSPEC",
        "LANG",
        "LC_ALL",
        "SYSTEMDRIVE",
    ];
    let mut out = Vec::new();
    for &key in SAFE_KEYS {
        if let Some(val) = env::var_os(key) {
            if let Ok(s) = val.into_string() {
                if !s.is_empty() {
                    out.push((key.to_string(), s));
                }
            }
        }
    }
    out
}

/// Environment allowlist for untrusted differential target/reference binaries:
/// strips real host `HOME`/`USERPROFILE`/`HOMEDRIVE`/`HOMEPATH` and redirects
/// them to an ephemeral scratch directory so target binaries cannot read user
/// secrets (`~/.ssh`, `~/.aws`, `~/.config/sigillum`).
pub fn untrusted_binary_env(scratch_home: &Path) -> Vec<(String, String)> {
    const SAFE_KEYS: &[&str] = &[
        "TEMP",
        "TMP",
        "TMPDIR",
        "PATHEXT",
        "COMSPEC",
        "LANG",
        "LC_ALL",
        "SYSTEMDRIVE",
    ];
    let home_s = scratch_home.to_string_lossy().into_owned();
    let mut out = vec![
        ("HOME".to_string(), home_s.clone()),
        ("USERPROFILE".to_string(), home_s),
    ];
    for &key in SAFE_KEYS {
        if let Some(val) = env::var_os(key) {
            if let Ok(s) = val.into_string() {
                if !s.is_empty() {
                    out.push((key.to_string(), s));
                }
            }
        }
    }
    out
}

/// Probes availability of out-of-process tools without mutating disk or toolchains.
#[derive(Debug, Clone, Copy, Default)]
pub struct AdapterProbe;

impl AdapterProbe {
    /// Probes trusted OS `git` presence and version (never consulting `PATH`).
    pub fn probe_git() -> LedgerItem {
        if TrustedGit::probe() != ToolLedgerState::Pass {
            return LedgerItem::new(
                "git",
                ToolLedgerState::NotInstalled,
                "trusted OS git binary not found at fixed system paths",
            );
        }
        match TrustedGit::run(&["--version"], Duration::from_secs(3), 4096, &[]) {
            Ok(out) if !out.timed_out && out.exit_code == 0 => {
                let ver =
                    first_nonempty_line(&out.stdout).unwrap_or_else(|| "git available".to_string());
                LedgerItem::new("git", ToolLedgerState::Pass, ver)
            }
            Ok(out) => LedgerItem::new(
                "git",
                ToolLedgerState::Fail,
                format!("git --version exited {}", out.exit_code),
            ),
            Err(e) => LedgerItem::new("git", e.state, e.message),
        }
    }

    /// Probes workspace `proptest` readiness via `cargo` presence and `Cargo.toml`.
    pub fn probe_proptest(project_root: &Path) -> LedgerItem {
        let cargo_bin = env::var("BILANX_CARGO_BIN").unwrap_or_else(|_| "cargo".to_string());
        if probe_binary(&cargo_bin) != ToolLedgerState::Pass {
            return LedgerItem::new(
                "proptest",
                ToolLedgerState::NotInstalled,
                "cargo not found in PATH",
            );
        }
        if project_root.join("Cargo.toml").is_file() {
            LedgerItem::new(
                "proptest",
                ToolLedgerState::NotRun,
                "workspace cargo test probe available",
            )
        } else {
            LedgerItem::new(
                "proptest",
                ToolLedgerState::NotRun,
                "no Cargo.toml at project_root",
            )
        }
    }

    /// Probes `cargo-fuzz` availability and sanitizer/nightly environment support.
    pub fn probe_cargo_fuzz() -> LedgerItem {
        let cargo_bin = env::var("BILANX_CARGO_FUZZ_BIN").unwrap_or_else(|_| "cargo".to_string());
        if probe_binary(&cargo_bin) != ToolLedgerState::Pass {
            return LedgerItem::new(
                "cargo-fuzz",
                ToolLedgerState::NotInstalled,
                "cargo not found in PATH",
            );
        }
        let env_owned = base_env_allowlist();
        let env_refs: Vec<(&str, &str)> = env_owned
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        match run_with_deadline(
            &cargo_bin,
            &["fuzz", "--version"],
            None,
            Duration::from_secs(5),
            8192,
            &env_refs,
        ) {
            Ok(out) if !out.timed_out && out.exit_code == 0 => {
                let ver = first_nonempty_line(&out.stdout)
                    .or_else(|| first_nonempty_line(&out.stderr))
                    .unwrap_or_else(|| "cargo-fuzz available".to_string());
                if cfg!(windows) && env::var_os("BILANX_CARGO_FUZZ_BIN").is_none() {
                    LedgerItem::new(
                        "cargo-fuzz",
                        ToolLedgerState::UnsupportedEnv,
                        format!("{ver} (libFuzzer sanitizers unsupported on Windows host)"),
                    )
                } else {
                    LedgerItem::new("cargo-fuzz", ToolLedgerState::NotRun, ver)
                }
            }
            Ok(out) => {
                let combined = format!(
                    "{} {}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                let lower = combined.to_ascii_lowercase();
                if lower.contains("no such command")
                    || lower.contains("not installed")
                    || lower.contains("not found")
                {
                    LedgerItem::new(
                        "cargo-fuzz",
                        ToolLedgerState::NotInstalled,
                        "cargo-fuzz not found in PATH",
                    )
                } else if lower.contains("nightly")
                    || lower.contains("sanitizer")
                    || lower.contains("unsupported")
                {
                    LedgerItem::new(
                        "cargo-fuzz",
                        ToolLedgerState::UnsupportedEnv,
                        first_nonempty_line(combined.as_bytes())
                            .unwrap_or_else(|| "cargo-fuzz unsupported in current env".to_string()),
                    )
                } else {
                    LedgerItem::new(
                        "cargo-fuzz",
                        ToolLedgerState::NotInstalled,
                        first_nonempty_line(combined.as_bytes())
                            .unwrap_or_else(|| "cargo-fuzz unavailable".to_string()),
                    )
                }
            }
            Err(e) => LedgerItem::new("cargo-fuzz", e.state, e.message),
        }
    }

    /// Probes built-in and optional external runners for `bilanx ready`.
    pub fn probe_all(project_root: &Path) -> Vec<LedgerItem> {
        vec![
            LedgerItem::new(
                "dual-binary",
                ToolLedgerState::Pass,
                "built-in pure-std runner",
            ),
            Self::probe_proptest(project_root),
            Self::probe_cargo_fuzz(),
            Self::probe_git(),
        ]
    }
}

/// Returns the first trimmed non-empty line from arbitrary process output bytes.
pub fn first_nonempty_line(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    for line in text.lines() {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}
