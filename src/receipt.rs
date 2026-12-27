//! Git-tree-stamped Schema v1 divergence receipts and isolated temp-sandbox stamping.
//!
//! First-principles invariant: provenance stamping MUST capture the exact working
//! tree (clean or dirty) for passive `Adsertio` (`bilanx:`) verification WITHOUT
//! ever writing to or locking the repository's real `.git/index` or `.git/objects/`.
//! We copy the existing index into a private OS-temp directory, point
//! `GIT_OBJECT_DIRECTORY` at an ephemeral temp object store with
//! `GIT_ALTERNATE_OBJECT_DIRECTORIES` reading the repo's real objects read-only,
//! exclude `.bilanx/` BEFORE staging via git pathspec magic (`:(exclude).bilanx`),
//! run `git write-tree`, and delete the entire temp directory in `Drop`.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::adapters::{checked_deadline, LedgerItem};
use crate::corpus::{atomic_write, RegressionCorpus, ReproducerRecord, StoreLock};
use crate::git_exec::TrustedGit;
use crate::path_guard::PathGuard;
use crate::velum::compact::{
    shape_json_items, CompactConfig, CompactJson, DEFAULT_MAX_BYTES, DEFAULT_VERBOSE_HINT,
};
use crate::velum::crypto::id_hex;
use crate::velum::json::JsonValue;
use crate::velum::os_tools::ToolLedgerState;
use crate::velum::root::{has_git_marker, normalize_separators, strip_verbatim_prefix};

/// Default overall timeout for isolated working-tree `git_tree` provenance stamping (60 s).
pub const DEFAULT_GIT_PROVENANCE_TIMEOUT_MS: u64 = 60_000;

/// Shared suite tool-state dotdirs excluded from untracked working-tree staging
/// so clean repos with sibling tool stores always produce `git_tree == HEAD^{tree}`.
const SUITE_TOOL_STATE_DIRS: &[&str] = &[
    ".adsertio",
    ".atlas",
    ".bilanx",
    ".certum",
    ".chisel",
    ".coordinationhub",
    ".fabrica",
    ".hub",
    ".legatus",
    ".libellus",
    ".limes",
    ".mem-harness",
    ".mnema",
    ".praxis",
    ".probatio",
    ".relatum",
    ".sigillum",
    ".stele",
    ".stele-context",
    ".swarmnotes",
    ".swarmwork",
    ".trammel",
    ".vigil",
    ".wikifier",
    ".wikifier_staging",
    "_harness",
];

/// Allowed Schema v1 `mode` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunMode {
    DualBinary,
    Proptest,
    CargoFuzz,
}

impl RunMode {
    /// Canonical wire string for `mode`.
    pub fn as_str(self) -> &'static str {
        match self {
            RunMode::DualBinary => "dual_binary",
            RunMode::Proptest => "proptest",
            RunMode::CargoFuzz => "cargo_fuzz",
        }
    }
}

/// Allowed Schema v1 `status` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiptStatus {
    Pass,
    Fail,
    Error,
}

impl ReceiptStatus {
    /// Canonical wire string for `status`.
    pub fn as_str(self) -> &'static str {
        match self {
            ReceiptStatus::Pass => "pass",
            ReceiptStatus::Fail => "fail",
            ReceiptStatus::Error => "error",
        }
    }
}

/// Schema v1 structured divergence receipt emitted by `run`, `replay`, `proptest`, and `fuzz`.
#[derive(Debug, Clone)]
pub struct DivergenceReceipt {
    pub schema_version: u32,
    pub tool: String,
    pub git_commit: Option<String>,
    pub git_tree: Option<String>,
    pub mode: RunMode,
    pub compare: String,
    pub seed: u64,
    pub cases_executed: u64,
    pub divergences_found: u64,
    pub status: ReceiptStatus,
    pub reproducers: Vec<ReproducerRecord>,
    pub tool_ledger: Vec<LedgerItem>,
}

impl DivergenceReceipt {
    /// Computes `git_commit` (`HEAD`) and working-tree `git_tree` using a private
    /// temporary index file removed unconditionally in `Drop`.
    pub fn stamp_git_provenance(
        project_root: &Path,
    ) -> (Option<String>, Option<String>, LedgerItem) {
        Self::stamp_git_provenance_with_timeout(
            project_root,
            Duration::from_millis(DEFAULT_GIT_PROVENANCE_TIMEOUT_MS),
        )
    }

    /// Computes `git_commit` and working-tree `git_tree` within an explicit overall `timeout`.
    pub fn stamp_git_provenance_with_timeout(
        project_root: &Path,
        timeout: Duration,
    ) -> (Option<String>, Option<String>, LedgerItem) {
        if !has_git_marker(project_root) {
            return (
                None,
                None,
                LedgerItem::new(
                    "git",
                    ToolLedgerState::NotRun,
                    "project_root is not a git repository",
                ),
            );
        }
        if TrustedGit::probe() != ToolLedgerState::Pass {
            return (
                None,
                None,
                LedgerItem::new(
                    "git",
                    ToolLedgerState::NotInstalled,
                    "trusted OS git binary not found at fixed system paths",
                ),
            );
        }
        if timeout.is_zero() {
            return (
                None,
                None,
                LedgerItem::new("git", ToolLedgerState::Fail, "git command timed out"),
            );
        }

        let deadline = checked_deadline(timeout);
        let root_str = strip_verbatim_prefix(project_root)
            .to_string_lossy()
            .into_owned();
        let git_commit = run_git(&root_str, &["rev-parse", "HEAD"], None, deadline)
            .ok()
            .filter(|s| is_git_hex_oid(s));

        let git_dir_raw = match run_git(&root_str, &["rev-parse", "--git-dir"], None, deadline) {
            Ok(d) => d,
            Err(e) => {
                return (
                    git_commit,
                    None,
                    LedgerItem::new("git", ToolLedgerState::Fail, e),
                );
            }
        };
        let git_common_raw = run_git(
            &root_str,
            &["rev-parse", "--git-common-dir"],
            None,
            deadline,
        )
        .unwrap_or_else(|_| git_dir_raw.clone());
        let resolve_git_path = |raw: &str| {
            let p = PathBuf::from(raw);
            let joined = if p.is_absolute() {
                p
            } else {
                project_root.join(p)
            };
            fs::canonicalize(&joined)
                .map(|c| strip_verbatim_prefix(&c))
                .unwrap_or(joined)
        };
        let git_dir_path = resolve_git_path(&git_dir_raw);
        let real_objects_dir = resolve_git_path(&git_common_raw).join("objects");

        let temp_guard = match TempGitIndex::create() {
            Ok(g) => g,
            Err(e) => {
                return (
                    git_commit,
                    None,
                    LedgerItem::new("git", ToolLedgerState::Fail, e),
                );
            }
        };

        let real_index = git_dir_path.join("index");
        if real_index.is_file() {
            if let Err(e) = fs::copy(&real_index, temp_guard.index_path()) {
                return (
                    git_commit,
                    None,
                    LedgerItem::new(
                        "git",
                        ToolLedgerState::Fail,
                        format!("failed to copy git index to temp: {e}"),
                    ),
                );
            }
        }

        let sandbox = GitSandboxEnv {
            index_file: temp_guard.index_path().to_string_lossy().into_owned(),
            objects_dir: temp_guard.objects_path().to_string_lossy().into_owned(),
            alt_objects_dir: format_git_alt_dir(&real_objects_dir),
        };
        // Drop any pre-cached `.bilanx` entries from the temp index and exclude all
        // shared suite tool-state dotdirs via an ephemeral `core.excludesFile` so
        // sibling tool stores never pollute `git_tree` and zero bytes touch real `.git/objects/`.
        let _ = run_git(
            &root_str,
            &["rm", "-r", "--cached", "--ignore-unmatch", "--", ".bilanx"],
            Some(&sandbox),
            deadline,
        );
        let exclude_cfg = format!(
            "core.excludesFile={}",
            normalize_separators(&strip_verbatim_prefix(temp_guard.exclude_path()))
        );
        if let Err(e) = run_git(
            &root_str,
            &["-c", &exclude_cfg, "add", "-A"],
            Some(&sandbox),
            deadline,
        ) {
            return (
                git_commit,
                None,
                LedgerItem::new("git", ToolLedgerState::Fail, e),
            );
        }
        match run_git(&root_str, &["write-tree"], Some(&sandbox), deadline) {
            Ok(tree) if is_git_hex_oid(&tree) => (
                git_commit,
                Some(tree),
                LedgerItem::new(
                    "git",
                    ToolLedgerState::Pass,
                    "working tree stamped via isolated temp index and object store",
                ),
            ),
            Ok(other) => (
                git_commit,
                None,
                LedgerItem::new(
                    "git",
                    ToolLedgerState::Fail,
                    format!("unexpected write-tree output: {other}"),
                ),
            ),
            Err(e) => (
                git_commit,
                None,
                LedgerItem::new("git", ToolLedgerState::Fail, e),
            ),
        }
    }

    /// Returns `true` when `project_root` is a git repository that failed to produce `git_tree`.
    pub fn provenance_failed(git_tree: &Option<String>, git_ledger: &LedgerItem) -> bool {
        git_tree.is_none() && git_ledger.status != ToolLedgerState::NotRun
    }

    /// Serializes the full untruncated Schema v1 JSON object for disk receipts and verbose mode.
    pub fn to_full_json(&self) -> JsonValue {
        let mut fields = self.base_fields();
        let repros: Vec<JsonValue> = self
            .reproducers
            .iter()
            .map(ReproducerRecord::to_json)
            .collect();
        fields.push(("reproducers", JsonValue::Array(repros)));
        fields.push(("truncated_count", JsonValue::Int(0)));
        fields.push(("verbose_hint", JsonValue::Null));
        JsonValue::object(fields)
    }

    /// Serializes with compact-by-default shaping (`<= 2048` bytes unless `verbose == true`).
    pub fn to_json_shaped(&self, verbose: bool) -> CompactJson {
        if verbose {
            let value = self.to_full_json();
            let serialized = value.to_json_string();
            let original_bytes = serialized.len();
            return CompactJson {
                value,
                serialized,
                truncated: false,
                truncated_count: 0,
                original_bytes,
                verbose_hint: None,
            };
        }

        let config = CompactConfig::compact(DEFAULT_MAX_BYTES).with_hint(DEFAULT_VERBOSE_HINT);
        let repros: Vec<JsonValue> = self
            .reproducers
            .iter()
            .map(ReproducerRecord::to_json)
            .collect();
        let mut shaped = shape_json_items(self.base_fields(), "reproducers", repros, &config);

        if !shaped.truncated {
            let mut with_null = shaped.value.clone();
            with_null.set_key("verbose_hint", JsonValue::Null);
            let ser = with_null.to_json_string();
            if ser.len() <= config.max_bytes {
                shaped.value = with_null;
                shaped.serialized = ser;
            }
        }
        shaped
    }

    /// Persists the full receipt atomically under `<store_dir>/receipts/`.
    pub fn write_to_store(&self, corpus: &RegressionCorpus) -> Result<PathBuf, String> {
        corpus.validate_store().map_err(|e| e.to_string())?;
        let dir = corpus.receipts_dir();
        PathGuard::check_no_symlinks_or_reparse(&dir, "receipts dir").map_err(|e| e.to_string())?;
        fs::create_dir_all(&dir)
            .map_err(|e| format!("failed to create receipts dir '{}': {e}", dir.display()))?;
        let _lock = StoreLock::acquire(&dir.join(".receipts.lock"))?;
        let payload = self.to_full_json().to_json_pretty();
        let latest = dir.join("latest.json");
        atomic_write(&latest, payload.as_bytes())?;
        let mode_path = dir.join(format!("{}-latest.json", self.mode.as_str()));
        atomic_write(&mode_path, payload.as_bytes())?;
        Ok(latest)
    }

    /// Returns `true` strictly when status is `Pass`, at least one case executed,
    /// zero divergences occurred, and git provenance succeeded if inside a git repo.
    pub fn is_pass(&self) -> bool {
        let provenance_ok = self.git_tree.is_some()
            || !self
                .tool_ledger
                .iter()
                .any(|item| item.tool == "git" && item.status != ToolLedgerState::NotRun);
        self.status == ReceiptStatus::Pass
            && self.cases_executed >= 1
            && self.divergences_found == 0
            && provenance_ok
    }

    fn base_fields(&self) -> Vec<(&'static str, JsonValue)> {
        let commit_val = match &self.git_commit {
            Some(c) => JsonValue::Str(c.clone()),
            None => JsonValue::Null,
        };
        let tree_val = match &self.git_tree {
            Some(t) => JsonValue::Str(t.clone()),
            None => JsonValue::Null,
        };
        let ledger: Vec<JsonValue> = self.tool_ledger.iter().map(LedgerItem::to_json).collect();
        vec![
            (
                "schema_version",
                JsonValue::Int(i64::from(self.schema_version)),
            ),
            ("tool", JsonValue::Str(self.tool.clone())),
            ("git_commit", commit_val),
            ("git_tree", tree_val),
            ("mode", JsonValue::Str(self.mode.as_str().to_string())),
            ("compare", JsonValue::Str(self.compare.clone())),
            (
                "seed",
                JsonValue::Int(self.seed.min(i64::MAX as u64) as i64),
            ),
            (
                "cases_executed",
                JsonValue::Int(self.cases_executed.min(i64::MAX as u64) as i64),
            ),
            (
                "divergences_found",
                JsonValue::Int(self.divergences_found.min(i64::MAX as u64) as i64),
            ),
            ("status", JsonValue::Str(self.status.as_str().to_string())),
            ("tool_ledger", JsonValue::Array(ledger)),
        ]
    }
}

struct TempGitIndex {
    dir: PathBuf,
    index_file: PathBuf,
    objects_dir: PathBuf,
    exclude_file: PathBuf,
}

impl TempGitIndex {
    fn create() -> Result<Self, String> {
        let dir = env::temp_dir().join(format!("bilanx-git-idx-{}", id_hex(8)));
        let objects_dir = dir.join("objects");
        fs::create_dir_all(&objects_dir)
            .map_err(|e| format!("failed to create temp git sandbox dir: {e}"))?;
        let index_file = dir.join("index");
        let exclude_file = dir.join("exclude");
        let excludes = SUITE_TOOL_STATE_DIRS
            .iter()
            .fold(String::new(), |mut s, d| {
                s.extend(["/", d, "/\n/", d, "\n"]);
                s
            });
        fs::write(&exclude_file, excludes.as_bytes())
            .map_err(|e| format!("failed to write temp git exclude file: {e}"))?;
        Ok(Self {
            dir,
            index_file,
            objects_dir,
            exclude_file,
        })
    }

    fn index_path(&self) -> &Path {
        &self.index_file
    }

    fn objects_path(&self) -> &Path {
        &self.objects_dir
    }

    fn exclude_path(&self) -> &Path {
        &self.exclude_file
    }
}

impl Drop for TempGitIndex {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

struct GitSandboxEnv {
    index_file: String,
    objects_dir: String,
    alt_objects_dir: String,
}

fn format_git_alt_dir(path: &Path) -> String {
    let raw = path.to_string_lossy().into_owned();
    let sep = if cfg!(windows) { ';' } else { ':' };
    if raw.contains(sep) || raw.starts_with('"') {
        format!("\"{}\"", raw.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        raw
    }
}

fn run_git(
    root_str: &str,
    sub_args: &[&str],
    sandbox: Option<&GitSandboxEnv>,
    deadline: Instant,
) -> Result<String, String> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err("git command timed out".to_string());
    }
    let mut args = vec!["--no-optional-locks", "-C", root_str];
    args.extend_from_slice(sub_args);

    let mut sandbox_env: Vec<(&str, &str)> = Vec::new();
    if let Some(sb) = sandbox {
        sandbox_env.push(("GIT_INDEX_FILE", sb.index_file.as_str()));
        sandbox_env.push(("GIT_OBJECT_DIRECTORY", sb.objects_dir.as_str()));
        sandbox_env.push((
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            sb.alt_objects_dir.as_str(),
        ));
    }

    let out = TrustedGit::run_in_repo(
        Path::new(root_str),
        &args,
        remaining,
        64 * 1024,
        &sandbox_env,
    )
    .map_err(|e| e.to_string())?;
    if out.timed_out {
        return Err("git command timed out".to_string());
    }
    if out.exit_code != 0 {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("git exited {}: {stderr}", out.exit_code));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn is_git_hex_oid(s: &str) -> bool {
    (s.len() == 40 || s.len() == 64) && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}
