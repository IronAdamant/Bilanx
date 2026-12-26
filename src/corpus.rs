//! Externalized regression corpus management, SHA-256 deduplication, atomic
//! persistence, fast replay loading, and operator-only promotion to `tests/corpus/`.
//!
//! First-principles design: raw fuzzing/differential corpora live outside tracked
//! git paths (`--store-dir` -> `BILANX_STORE_DIR` -> `<project_root>/.bilanx/`)
//! so git history stays lean. Every saved reproducer is content-addressed via
//! `input_sha256` (`sha256:<64-hex>`) and written atomically via temp-file rename.

use std::collections::BTreeMap;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use crate::path_guard::{PathGuard, PathGuardError};
use crate::velum::crypto::{id_hex, sha256_hex};
use crate::velum::json::JsonValue;

const MAX_SEED_FILE_BYTES: u64 = 1024 * 1024;
const MAX_SEED_FILES: usize = 512;
const LOCK_WAIT_LIMIT: Duration = Duration::from_secs(15);
const LOCK_STALE_AGE: Duration = Duration::from_secs(30);

/// Pure-`std` cross-process exclusive lock file (`O_CREAT | O_EXCL` / `CREATE_NEW`).
pub struct StoreLock(PathBuf);

impl StoreLock {
    /// Acquires an exclusive lock at `path`, waiting up to 15 s and breaking stale locks.
    pub fn acquire(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            no_symlinks(parent, "lock dir")?;
            fs::create_dir_all(parent).map_err(|e| format!("create lock dir: {e}"))?;
        }
        let (start, mut perm_retries) = (Instant::now(), 0u32);
        loop {
            match OpenOptions::new().write(true).create_new(true).open(path) {
                Ok(mut f) => {
                    let _ = writeln!(f, "pid={}", std::process::id());
                    return Ok(Self(path.to_path_buf()));
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                    reject_symlink_leaf(path, "lock path")?;
                    let stale = fs::symlink_metadata(path)
                        .ok()
                        .filter(|m| !PathGuard::is_symlink_or_reparse(m))
                        .and_then(|m| m.modified().ok())
                        .and_then(|t| SystemTime::now().duration_since(t).ok())
                        .is_some_and(|age| age >= LOCK_STALE_AGE);
                    if stale {
                        let _ = fs::remove_file(path);
                        continue;
                    }
                    if start.elapsed() >= LOCK_WAIT_LIMIT {
                        return Err(format!("timed out waiting for lock '{}'", path.display()));
                    }
                    thread::sleep(Duration::from_millis(5));
                }
                Err(e)
                    if cfg!(windows)
                        && e.kind() == ErrorKind::PermissionDenied
                        && perm_retries < 50 =>
                {
                    perm_retries += 1;
                    thread::sleep(Duration::from_millis(5));
                }
                Err(e) => return Err(format!("acquire lock '{}': {e}", path.display())),
            }
        }
    }
}

impl Drop for StoreLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Metadata record for a persisted minimized divergence reproducer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReproducerRecord {
    pub id: String,
    pub input_sha256: String,
    pub minimized_input_path: String,
    pub original_bytes: usize,
    pub minimized_bytes: usize,
    pub shrink_steps: usize,
    pub ref_exit_code: i32,
    pub target_exit_code: i32,
    pub diff_summary: String,
}

impl ReproducerRecord {
    /// Serializes this reproducer record to the canonical Schema v1 JSON object.
    pub fn to_json(&self) -> JsonValue {
        let s = |v: &str| JsonValue::Str(v.to_string());
        let i = |v: usize| JsonValue::Int(v as i64);
        JsonValue::object(vec![
            ("id", s(&self.id)),
            ("input_sha256", s(&self.input_sha256)),
            ("minimized_input_path", s(&self.minimized_input_path)),
            ("original_bytes", i(self.original_bytes)),
            ("minimized_bytes", i(self.minimized_bytes)),
            ("shrink_steps", i(self.shrink_steps)),
            ("ref_exit_code", JsonValue::Int(self.ref_exit_code as i64)),
            (
                "target_exit_code",
                JsonValue::Int(self.target_exit_code as i64),
            ),
            ("diff_summary", s(&self.diff_summary)),
        ])
    }

    /// Parses a reproducer record back from `reproducers/index.json`.
    pub fn from_json(val: &JsonValue) -> Option<Self> {
        let s = |k| {
            val.get(k)
                .and_then(JsonValue::as_str)
                .unwrap_or("")
                .to_string()
        };
        let u = |k| val.get(k).and_then(JsonValue::as_u64).unwrap_or(0) as usize;
        let i = |k| val.get(k).and_then(JsonValue::as_i64).unwrap_or(0) as i32;
        Some(Self {
            id: val.get("id")?.as_str()?.to_string(),
            input_sha256: val.get("input_sha256")?.as_str()?.to_string(),
            minimized_input_path: s("minimized_input_path"),
            original_bytes: u("original_bytes"),
            minimized_bytes: u("minimized_bytes"),
            shrink_steps: u("shrink_steps"),
            ref_exit_code: i("ref_exit_code"),
            target_exit_code: i("target_exit_code"),
            diff_summary: s("diff_summary"),
        })
    }
}

/// Loaded reproducer metadata paired with its raw input bytes for replay.
#[derive(Debug, Clone)]
pub struct StoredReproducer {
    pub record: ReproducerRecord,
    pub bytes: Vec<u8>,
}

/// Read-only inspection summary used by `ReadyProbe` without mutating disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorpusInspection {
    pub store_exists: bool,
    pub reproducer_count: usize,
    pub error: Option<String>,
}

/// Manages externalized reproducer storage, replay loading, and operator promotion.
#[derive(Debug, Clone)]
pub struct RegressionCorpus {
    store_dir: PathBuf,
}

impl RegressionCorpus {
    /// Resolves store directory precedence: `--store-dir` -> `BILANX_STORE_DIR` -> `<root>/.bilanx/`.
    pub fn resolve_store_dir(project_root: &Path, explicit: Option<&Path>) -> PathBuf {
        if let Some(dir) = explicit {
            return dir.to_path_buf();
        }
        if let Some(env_val) = env::var_os("BILANX_STORE_DIR") {
            let candidate = PathBuf::from(env_val);
            if !candidate.as_os_str().is_empty() {
                return candidate;
            }
        }
        project_root.join(".bilanx")
    }

    /// Resolves store directory precedence and validates it against `.git`/`.sigillum`,
    /// DOS devices, ADS, and ancestor/leaf symlinks or Windows reparse points.
    pub fn resolve_store_dir_checked(
        project_root: &Path,
        explicit: Option<&Path>,
    ) -> Result<PathBuf, PathGuardError> {
        PathGuard::validate_store_dir(&Self::resolve_store_dir(project_root, explicit))
    }

    /// Validates this corpus's bound `store_dir` before any read or write.
    pub fn validate_store(&self) -> Result<(), PathGuardError> {
        PathGuard::validate_store_dir(&self.store_dir).map(|_| ())
    }

    /// Creates a corpus handle bound to `store_dir`.
    pub fn new(store_dir: PathBuf) -> Self {
        Self { store_dir }
    }

    /// Root directory of the externalized store.
    pub fn store_dir(&self) -> &Path {
        &self.store_dir
    }

    /// Directory containing minimized `.bin` reproducers and `index.json`.
    pub fn reproducers_dir(&self) -> PathBuf {
        self.store_dir.join("reproducers")
    }

    /// Directory containing stamped divergence receipts.
    pub fn receipts_dir(&self) -> PathBuf {
        self.store_dir.join("receipts")
    }

    /// Inspects corpus health read-only (never creates directories or files).
    pub fn inspect(&self) -> CorpusInspection {
        let mk = |store_exists, reproducer_count, error| CorpusInspection {
            store_exists,
            reproducer_count,
            error,
        };
        if let Err(e) = self.validate_store() {
            return mk(false, 0, Some(e.to_string()));
        }
        let store_meta = match no_symlinks(&self.store_dir, "store_dir") {
            Ok(Some(m)) => m,
            Ok(None) => return mk(false, 0, None),
            Err(e) => return mk(true, 0, Some(e)),
        };
        if !store_meta.is_dir() {
            return mk(
                true,
                0,
                Some(format!(
                    "store path '{}' is not a directory",
                    self.store_dir.display()
                )),
            );
        }
        match self.load_reproducers() {
            Ok(items) => mk(true, items.len(), None),
            Err(e) => mk(true, 0, Some(e)),
        }
    }

    /// Persists a minimized reproducer atomically, deduplicating by `input_sha256`.
    #[allow(clippy::too_many_arguments)]
    pub fn save_reproducer(
        &self,
        input: &[u8],
        original_bytes: usize,
        shrink_steps: usize,
        ref_exit_code: i32,
        target_exit_code: i32,
        diff_summary: &str,
    ) -> Result<ReproducerRecord, String> {
        self.validate_store().map_err(|e| e.to_string())?;
        let rep_dir = self.reproducers_dir();
        no_symlinks(&rep_dir, "reproducers dir")?;
        fs::create_dir_all(&rep_dir)
            .map_err(|e| format!("failed to create reproducers dir: {e}"))?;
        let _lock = StoreLock::acquire(&rep_dir.join(".corpus.lock"))?;

        let index_path = rep_dir.join("index.json");
        let mut records = if no_symlinks(&index_path, "index.json")?.is_some() {
            read_manifest(&index_path)?
        } else {
            Vec::new()
        };

        let input_sha256 = format!("sha256:{}", sha256_hex(input));
        if let Some(existing) = records.iter_mut().find(|r| r.input_sha256 == input_sha256) {
            let file_path = rep_dir.join(format!("{}.bin", existing.id));
            if no_symlinks(&file_path, "reproducer")?.is_none_or(|m| !m.is_file()) {
                atomic_write(&file_path, input)?;
            }
            existing.minimized_input_path = file_path.to_string_lossy().into_owned();
            existing.ref_exit_code = ref_exit_code;
            existing.target_exit_code = target_exit_code;
            existing.diff_summary = diff_summary.to_string();
            let cloned = existing.clone();
            write_manifest(&index_path, &records)?;
            return Ok(cloned);
        }

        let id = next_reproducer_id(&records, &rep_dir);
        let file_path = rep_dir.join(format!("{id}.bin"));
        no_symlinks(&file_path, "reproducer")?;
        atomic_write(&file_path, input)?;

        let record = ReproducerRecord {
            id,
            input_sha256,
            minimized_input_path: file_path.to_string_lossy().into_owned(),
            original_bytes,
            minimized_bytes: input.len(),
            shrink_steps,
            ref_exit_code,
            target_exit_code,
            diff_summary: diff_summary.to_string(),
        };
        records.push(record.clone());
        write_manifest(&index_path, &records)?;
        Ok(record)
    }

    /// Loads all persisted reproducers (sorted deterministically by `id`) for replay.
    ///
    /// Rejects symlinks and Windows reparse points on ancestors, store/reproducers
    /// directories, `index.json`, and every reproducer `.bin` leaf.
    pub fn load_reproducers(&self) -> Result<Vec<StoredReproducer>, String> {
        self.validate_store().map_err(|e| e.to_string())?;
        let rep_dir = self.reproducers_dir();
        let Some(rep_meta) = no_symlinks(&rep_dir, "reproducers dir")? else {
            return Ok(Vec::new());
        };
        if !rep_meta.is_dir() {
            return Err(format!(
                "reproducers path '{}' is not a directory",
                rep_dir.display()
            ));
        }

        let index_path = rep_dir.join("index.json");
        let mut by_id: BTreeMap<String, ReproducerRecord> = BTreeMap::new();
        if no_symlinks(&index_path, "reproducer index")?.is_some() {
            for rec in
                read_manifest(&index_path).map_err(|e| format!("corrupt reproducer index: {e}"))?
            {
                by_id.insert(rec.id.clone(), rec);
            }
        }

        let mut bin_files: Vec<(String, PathBuf)> = Vec::new();
        for (path, _) in PathGuard::list_regular_files_no_symlinks(&rep_dir, "reproducer entry")
            .map_err(|e| e.to_string())?
        {
            if let Some(stem) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".bin"))
            {
                bin_files.push((stem.to_string(), path));
            }
        }
        bin_files.sort_by(|a, b| a.0.cmp(&b.0));

        let mut out = Vec::with_capacity(bin_files.len());
        for (id, path) in bin_files {
            let bytes = PathGuard::read_regular_file_no_symlinks(&path, "reproducer", None)
                .map_err(|e| e.to_string())?;
            let digest = format!("sha256:{}", sha256_hex(&bytes));
            let record = match by_id.remove(&id) {
                Some(mut rec) => {
                    rec.input_sha256 = digest;
                    rec.minimized_bytes = bytes.len();
                    rec.minimized_input_path = path.to_string_lossy().into_owned();
                    rec
                }
                None => ReproducerRecord {
                    id,
                    input_sha256: digest,
                    minimized_input_path: path.to_string_lossy().into_owned(),
                    original_bytes: bytes.len(),
                    minimized_bytes: bytes.len(),
                    shrink_steps: 0,
                    ref_exit_code: 0,
                    target_exit_code: 0,
                    diff_summary: "loaded from external corpus".to_string(),
                },
            };
            out.push(StoredReproducer { record, bytes });
        }
        Ok(out)
    }

    /// Loads bounded seed files from an optional `--corpus-dir` sorted by filename.
    ///
    /// Rejects symlinks and Windows reparse points on ancestors, `dir`, and every leaf entry.
    pub fn load_seed_dir(dir: &Path) -> Result<Vec<Vec<u8>>, String> {
        let valid_dir =
            PathGuard::validate_existing_dir(dir, "corpus_dir").map_err(|e| e.to_string())?;
        let mut files = PathGuard::list_regular_files_no_symlinks(&valid_dir, "corpus seed")
            .map_err(|e| e.to_string())?;
        files.sort_by(|a, b| a.0.cmp(&b.0));
        let mut out = Vec::new();
        for (path, len) in files.into_iter().take(MAX_SEED_FILES) {
            if len > MAX_SEED_FILE_BYTES {
                continue;
            }
            let bytes = PathGuard::read_regular_file_no_symlinks(
                &path,
                "corpus seed",
                Some(MAX_SEED_FILE_BYTES),
            )
            .map_err(|e| e.to_string())?;
            out.push(bytes);
        }
        Ok(out)
    }

    /// Operator CLI-only promotion: copies a single minimized reproducer into `dest_dir`
    /// inside `project_root` using `create_new(true)` so existing files are never clobbered.
    pub fn promote(
        &self,
        id: &str,
        project_root: &Path,
        dest_dir: &Path,
    ) -> Result<PathBuf, String> {
        if !is_safe_reproducer_id(id) {
            return Err(format!(
                "invalid reproducer id '{id}' (allowed: ASCII letters, digits, '-', '_')"
            ));
        }
        self.validate_store().map_err(|e| e.to_string())?;
        let rep_dir = self.reproducers_dir();
        no_symlinks(&rep_dir, "reproducers dir")?;
        let src = rep_dir.join(format!("{id}.bin"));
        let bytes = PathGuard::read_regular_file_no_symlinks(&src, "reproducer", None)
            .map_err(|e| e.to_string())?;

        let (canon_root, resolved_dest) =
            PathGuard::resolve_contained_dest(project_root, dest_dir).map_err(|e| e.to_string())?;
        fs::create_dir_all(&resolved_dest)
            .map_err(|e| format!("failed to create '{}': {e}", resolved_dest.display()))?;
        let canon_final = PathGuard::verify_post_create_contained(&canon_root, &resolved_dest)
            .map_err(|e| e.to_string())?;

        let target_path = canon_final.join(format!("{id}.bin"));
        reject_symlink_leaf(&target_path, "promote target")?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target_path)
            .map_err(|e| {
                format!(
                    "failed to promote to '{}' (refusing overwrite): {e}",
                    target_path.display()
                )
            })?;
        file.write_all(&bytes)
            .and_then(|()| file.flush())
            .map_err(|e| format!("failed writing promoted file: {e}"))?;
        Ok(target_path)
    }
}

/// Writes `bytes` atomically to `path` via a unique sibling temp file and rename.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("path '{}' has no parent directory", path.display()))?;
    no_symlinks(parent, "write target dir")?;
    reject_symlink_leaf(path, "atomic_write target")?;
    fs::create_dir_all(parent)
        .map_err(|e| format!("failed to create '{}': {e}", parent.display()))?;
    let tmp_name = format!(
        ".tmp-{}-{}.part",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("file"),
        id_hex(6)
    );
    let tmp_path = parent.join(tmp_name);
    let write_res = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .and_then(|mut f| {
            f.write_all(bytes)?;
            f.flush()
        });
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("atomic temp write failed: {e}"));
    }
    let mut last_err = None;
    for _ in 0..20 {
        match fs::rename(&tmp_path, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                if let Err(sym_err) = reject_symlink_leaf(path, "atomic_write target") {
                    let _ = fs::remove_file(&tmp_path);
                    return Err(sym_err);
                }
                if fs::symlink_metadata(path).is_ok() {
                    let _ = fs::remove_file(path);
                }
                thread::sleep(Duration::from_millis(5));
            }
        }
    }
    let _ = fs::remove_file(&tmp_path);
    Err(format!(
        "atomic rename to '{}' failed: {}",
        path.display(),
        last_err.map(|e| e.to_string()).unwrap_or_default()
    ))
}

fn no_symlinks(path: &Path, label: &str) -> Result<Option<fs::Metadata>, String> {
    PathGuard::check_no_symlinks_or_reparse(path, label).map_err(|e| e.to_string())
}

fn reject_symlink_leaf(path: &Path, label: &str) -> Result<(), String> {
    if fs::symlink_metadata(path)
        .ok()
        .is_some_and(|m| PathGuard::is_symlink_or_reparse(&m))
    {
        return Err(format!(
            "{label} '{}' is a symlink or reparse point (refused)",
            path.display()
        ));
    }
    Ok(())
}

fn read_manifest(path: &Path) -> Result<Vec<ReproducerRecord>, String> {
    let raw_bytes = PathGuard::read_regular_file_no_symlinks(path, "reproducer manifest", None)
        .map_err(|e| e.to_string())?;
    let raw = String::from_utf8(raw_bytes)
        .map_err(|e| format!("manifest '{}' is not valid UTF-8: {e}", path.display()))?;
    let parsed = JsonValue::parse(&raw).map_err(|e| format!("invalid manifest JSON: {e}"))?;
    let arr = parsed
        .get("reproducers")
        .and_then(JsonValue::as_array)
        .ok_or_else(|| "manifest missing 'reproducers' array".to_string())?;
    arr.iter()
        .map(|item| {
            ReproducerRecord::from_json(item)
                .ok_or_else(|| "manifest entry missing required fields".to_string())
        })
        .collect()
}

fn write_manifest(path: &Path, records: &[ReproducerRecord]) -> Result<(), String> {
    let items: Vec<JsonValue> = records.iter().map(ReproducerRecord::to_json).collect();
    let doc = JsonValue::object(vec![
        ("schema_version", JsonValue::Int(1)),
        ("reproducers", JsonValue::Array(items)),
    ]);
    atomic_write(path, doc.to_json_pretty().as_bytes())
}

fn next_reproducer_id(records: &[ReproducerRecord], rep_dir: &Path) -> String {
    let mut n = 1usize;
    loop {
        let cand = format!("div-{n:03}");
        if !records.iter().any(|r| r.id == cand)
            && fs::symlink_metadata(rep_dir.join(format!("{cand}.bin"))).is_err()
        {
            return cand;
        }
        n += 1;
    }
}

fn is_safe_reproducer_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('-')
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && !PathGuard::is_reserved_dos_device_segment(id)
}
