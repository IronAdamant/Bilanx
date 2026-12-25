//! Readiness probing and per-call `project_root` resolution with `$HOME`/root guards.
//!
//! First-principles contract:
//! - Resolves the nearest `.git` root (handling linked worktrees and Windows `\\?\`
//!   verbatim/NTFS paths) via `velum::root` and hard-refuses `$HOME` and filesystem
//!   roots unless `allow_home_root: true` is explicitly passed.
//! - Separates 5-state corpus `HealthState` (`UNINDEXED | INDEXING | READY_EMPTY |
//!   READY | ERROR`) from 5-state external runner `ToolLedgerState` (`PASS | FAIL |
//!   NOT_INSTALLED | UNSUPPORTED_ENV | NOT_RUN`). Never writes to disk.

use std::env;
use std::path::{Path, PathBuf};

use crate::adapters::{AdapterProbe, LedgerItem};
use crate::corpus::RegressionCorpus;
use crate::velum::compact::{
    shape_json_object, CompactConfig, CompactJson, DEFAULT_MAX_BYTES, DEFAULT_VERBOSE_HINT,
};
use crate::velum::health::{HealthState, ReadyEnvelope};
use crate::velum::json::JsonValue;
use crate::velum::root::{discover_git_root, validate_root_path, RootError};

/// Resolves and validates `project_root`, enforcing `$HOME` and filesystem-root refusal.
///
/// Prefers the nearest enclosing `.git` root (including linked worktrees). If no
/// `.git` marker exists above a valid non-home, non-root directory, falls back to
/// that validated directory so standalone binary pairs can still be checked safely.
pub fn resolve_project_root(
    explicit: Option<&Path>,
    allow_home_root: bool,
) -> Result<PathBuf, RootError> {
    let start = match explicit {
        Some(p) => p.to_path_buf(),
        None => env::current_dir()
            .map_err(|e| RootError::InvalidPath(format!("cannot read current_dir: {e}")))?,
    };

    match discover_git_root(&start, allow_home_root) {
        Ok(root) => Ok(root),
        Err(RootError::NotGitRepo(resolved)) => {
            let clean = validate_root_path(&resolved, allow_home_root)?;
            if !clean.is_dir() {
                return Err(RootError::InvalidPath(format!(
                    "project_root directory does not exist: '{}'",
                    clean.display()
                )));
            }
            Ok(clean)
        }
        Err(err) => Err(err),
    }
}

/// Structured readiness report emitted by `bilanx ready --json` and `bilanx_ready`.
#[derive(Debug, Clone)]
pub struct ReadyReport {
    pub project_root: PathBuf,
    pub envelope: ReadyEnvelope,
    pub reproducer_count: usize,
    pub tool_ledger: Vec<LedgerItem>,
}

impl ReadyReport {
    /// Serializes the full Schema v1 readiness JSON envelope.
    pub fn to_full_json(&self) -> JsonValue {
        let fix_val = match &self.envelope.fix {
            Some(f) => JsonValue::Str(f.clone()),
            None => JsonValue::Null,
        };
        let ledger: Vec<JsonValue> = self.tool_ledger.iter().map(LedgerItem::to_json).collect();
        JsonValue::object(vec![
            ("schema_version", JsonValue::Int(1)),
            ("tool", JsonValue::Str(self.envelope.tool.clone())),
            ("version", JsonValue::Str(self.envelope.version.clone())),
            (
                "project_root",
                JsonValue::Str(self.project_root.to_string_lossy().into_owned()),
            ),
            ("ready", JsonValue::Bool(self.envelope.ready)),
            (
                "health",
                JsonValue::Str(self.envelope.health.as_str().to_string()),
            ),
            ("state", JsonValue::Str(self.envelope.state.clone())),
            ("summary", JsonValue::Str(self.envelope.summary.clone())),
            ("fix", fix_val),
            (
                "reproducer_count",
                JsonValue::Int(self.reproducer_count as i64),
            ),
            ("tool_ledger", JsonValue::Array(ledger)),
        ])
    }

    /// Serializes with compact-by-default shaping (`<= 2048` bytes unless `verbose`).
    pub fn to_json_shaped(&self, verbose: bool) -> CompactJson {
        let cfg = if verbose {
            CompactConfig::verbose()
        } else {
            CompactConfig::compact(DEFAULT_MAX_BYTES).with_hint(DEFAULT_VERBOSE_HINT)
        };
        shape_json_object(self.to_full_json(), &cfg)
    }

    /// Formats a concise human-readable readiness line for non-`--json` CLI output.
    pub fn to_human_line(&self) -> String {
        format!(
            "{} (project_root={}, reproducers={})",
            self.envelope.to_compact_line(),
            self.project_root.display(),
            self.reproducer_count
        )
    }
}

/// Read-only readiness probe combining corpus `HealthState` and runner `tool_ledger`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ReadyProbe;

impl ReadyProbe {
    /// Probes repository root validity, external corpus health, and runner availability.
    ///
    /// Performs zero disk writes.
    pub fn probe(
        &self,
        project_root: Option<&Path>,
        allow_home_root: bool,
        store_dir: Option<&Path>,
    ) -> Result<ReadyReport, RootError> {
        let root = resolve_project_root(project_root, allow_home_root)?;
        let resolved_store = RegressionCorpus::resolve_store_dir_checked(&root, store_dir)
            .map_err(|e| e.to_root_error())?;
        let corpus = RegressionCorpus::new(resolved_store);
        let inspection = corpus.inspect();
        let tool_ledger = AdapterProbe::probe_all(&root);

        let envelope = match inspection.error {
            Some(err) => ReadyEnvelope::new(
                "bilanx",
                env!("CARGO_PKG_VERSION"),
                HealthState::Error,
                format!("Externalized corpus error: {err}"),
            )
            .with_fix("Inspect or recreate external store directory (--store-dir)."),
            None if inspection.reproducer_count == 0 => ReadyEnvelope::new(
                "bilanx",
                env!("CARGO_PKG_VERSION"),
                HealthState::ReadyEmpty,
                "Externalized corpus initialized (0 reproducers); dual-binary runner ready.",
            ),
            None => ReadyEnvelope::new(
                "bilanx",
                env!("CARGO_PKG_VERSION"),
                HealthState::Ready,
                format!(
                    "Externalized corpus ready ({} reproducer(s)); dual-binary runner ready.",
                    inspection.reproducer_count
                ),
            ),
        };

        Ok(ReadyReport {
            project_root: root,
            envelope,
            reproducer_count: inspection.reproducer_count,
            tool_ledger,
        })
    }
}
