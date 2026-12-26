//! Symlink/reparse-point, NTFS aliasing, DOS device, `.git`/`.sigillum`, and
//! containment guards for corpus, store, seed, and promote paths.
//!
//! First-principles design: on Windows, `Path::is_file()` and `fs::metadata()`
//! silently follow file symlinks and NTFS directory junctions (`FILE_ATTRIBUTE_REPARSE_POINT`),
//! while NTFS strips trailing ASCII dots/spaces and maps reserved DOS device names
//! (`CON`, `CONIN$`, `NUL`, `COM1`..`COM9`, `LPT1`..`LPT9`) and Alternate Data Streams
//! (`:stream`). `PathGuard` validates every component lexically AND walks every existing
//! ancestor + leaf via `fs::symlink_metadata` so neither CLI nor MCP paths can escape
//! containment, exfiltrate host files, or mutate `.git/` / `.sigillum/`.

use std::env;
use std::error::Error;
use std::fmt;
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Component, Path, PathBuf};

use crate::velum::root::{
    has_ntfs_ads, is_filesystem_root, is_home_dir, strip_verbatim_prefix, RootError,
};

#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

/// Failure returned when a path violates security policy or structural requirements.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathGuardError {
    /// Security boundary violation (escape, symlink/reparse, `.git`/`.sigillum`, DOS device, ADS).
    PolicyDenied(String),
    /// Non-security validation or I/O failure (missing path, non-directory, read failure).
    Invalid(String),
}

impl PathGuardError {
    /// Converts this guard error into a [`RootError`] preserving policy-denied classification.
    pub fn to_root_error(self) -> RootError {
        match self {
            PathGuardError::PolicyDenied(msg) => RootError::UnsafePath(msg),
            PathGuardError::Invalid(msg) => RootError::InvalidPath(msg),
        }
    }
}

impl fmt::Display for PathGuardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PathGuardError::PolicyDenied(msg) | PathGuardError::Invalid(msg) => f.write_str(msg),
        }
    }
}

impl Error for PathGuardError {}

fn denied(msg: impl Into<String>) -> PathGuardError {
    PathGuardError::PolicyDenied(msg.into())
}

fn invalid(msg: impl Into<String>) -> PathGuardError {
    PathGuardError::Invalid(msg.into())
}

fn canon_clean(path: &Path, label: &str) -> Result<PathBuf, PathGuardError> {
    fs::canonicalize(path)
        .map(|p| strip_verbatim_prefix(&p))
        .map_err(|e| invalid(format!("canonicalize {label} '{}': {e}", path.display())))
}

/// Stateless path validator enforcing symlink, NTFS, device, and containment invariants.
#[derive(Debug, Clone, Copy, Default)]
pub struct PathGuard;

impl PathGuard {
    /// Returns `true` if `meta` describes a symlink or (on Windows) any NTFS reparse point
    /// such as a directory junction or mount point.
    #[cfg(windows)]
    pub fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
        use std::os::windows::fs::MetadataExt;
        meta.file_type().is_symlink()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }

    /// Returns `true` if `meta` describes a symbolic link.
    #[cfg(not(windows))]
    pub fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
        meta.file_type().is_symlink()
    }

    /// Returns `true` if a raw path segment resolves to a Windows reserved DOS device name
    /// (`CON`, `CONIN$`, `CONOUT$`, `CLOCK$`, `PRN`, `AUX`, `NUL`, `COM1`-`COM9`, `LPT1`-`LPT9`),
    /// with or without extensions, ADS suffixes, or trailing dots/spaces.
    pub fn is_reserved_dos_device_segment(seg: &str) -> bool {
        let base = seg
            .split(':')
            .next()
            .unwrap_or("")
            .trim_end_matches([' ', '.']);
        let stem = base.split('.').next().unwrap_or("").trim_end_matches(' ');
        if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "CLOCK$"]
            .iter()
            .any(|d| stem.eq_ignore_ascii_case(d))
        {
            return true;
        }
        let mut chars = stem.chars();
        let prefix: String = chars.by_ref().take(3).collect();
        let Some(fourth) = chars.next() else {
            return false;
        };
        chars.next().is_none()
            && (prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT"))
            && matches!(fourth, '1'..='9' | '¹' | '²' | '³')
    }

    /// Returns `true` if a path segment targets `.git` or `.sigillum` after stripping
    /// NTFS ADS suffixes and trailing ASCII dots/spaces (case-insensitive).
    pub fn is_protected_repo_segment(seg: &str) -> bool {
        let norm = seg
            .split(':')
            .next()
            .unwrap_or(seg)
            .trim_end_matches([' ', '.']);
        norm.eq_ignore_ascii_case(".git") || norm.eq_ignore_ascii_case(".sigillum")
    }

    /// Validates lexical path safety: rejects empty/NUL, Windows device namespaces,
    /// drive-relative paths, NTFS ADS, optional `..`, DOS devices, and `.git`/`.sigillum`.
    pub fn check_path_syntax(
        path: &Path,
        label: &str,
        forbid_parent_dir: bool,
    ) -> Result<(), PathGuardError> {
        let raw = path.to_string_lossy();
        if raw.trim().is_empty() {
            return Err(invalid(format!("{label} is empty")));
        }
        if raw.contains('\0') {
            return Err(invalid(format!("{label} contains NUL byte")));
        }
        if is_device_namespace(&raw) {
            return Err(denied(format!("{label} uses device namespace: '{raw}'")));
        }
        let stripped = strip_verbatim_prefix(path);
        let s = stripped.to_string_lossy();
        if is_drive_relative(&s) {
            return Err(denied(format!("{label} is drive-relative: '{raw}'")));
        }
        if has_ntfs_ads(path) {
            return Err(denied(format!("{label} contains NTFS ADS: '{raw}'")));
        }
        if forbid_parent_dir && path.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(denied(format!("{label} must not contain '..'")));
        }
        check_segments_safe(&s, label)
    }

    /// Walks every existing ancestor and leaf of `path` using `fs::symlink_metadata`,
    /// rejecting any symlink or Windows reparse point. Returns `Ok(None)` when `path`
    /// does not yet exist (and all existing ancestors are clean).
    pub fn check_no_symlinks_or_reparse(
        path: &Path,
        label: &str,
    ) -> Result<Option<fs::Metadata>, PathGuardError> {
        let abs = to_abs_no_canon(path)?;
        let (deepest, reached_end) = walk_existing_no_symlinks(&abs, label, false)?;
        Ok(if reached_end {
            deepest.map(|(_, _, m)| m)
        } else {
            None
        })
    }

    /// Validates an externalized `store_dir` (which may not exist yet) against `.git`/`.sigillum`,
    /// Windows DOS devices, ADS, `$HOME`/filesystem roots, and ancestor/leaf symlinks or reparse points.
    pub fn validate_store_dir(path: &Path) -> Result<PathBuf, PathGuardError> {
        Self::check_path_syntax(path, "store_dir", false)?;
        if is_filesystem_root(path) {
            return Err(denied(format!("store_dir is fs root '{}'", path.display())));
        }
        if is_home_dir(path) {
            return Err(denied(format!("store_dir is $HOME '{}'", path.display())));
        }
        Self::check_no_symlinks_or_reparse(path, "store_dir")?;
        let stripped = strip_verbatim_prefix(path);
        check_deepest_ancestor_canonical(&stripped, "store_dir")?;
        Ok(stripped)
    }

    /// Validates an existing directory (e.g. CLI `--corpus-dir`) rejecting symlinks/reparse
    /// points on ancestors & leaf, `.git`/`.sigillum`, DOS devices, and ADS.
    pub fn validate_existing_dir(path: &Path, label: &str) -> Result<PathBuf, PathGuardError> {
        Self::check_path_syntax(path, label, false)?;
        let meta = Self::check_no_symlinks_or_reparse(path, label)?
            .ok_or_else(|| invalid(format!("{label} '{}' does not exist", path.display())))?;
        if !meta.is_dir() {
            return Err(invalid(format!(
                "{label} '{}' is not a dir",
                path.display()
            )));
        }
        let canon = canon_clean(path, label)?;
        check_segments_safe(&canon.to_string_lossy(), label)?;
        Ok(canon)
    }

    /// Resolves and strictly confines an existing directory inside `project_root` (MCP `corpus_dir`).
    ///
    /// Rejects escapes lexically before probing disk so outside paths cannot act as an
    /// existence oracle, then verifies no ancestor/leaf symlink or reparse point, no
    /// `.git`/`.sigillum`, no ADS, and no DOS device names.
    pub fn resolve_confined_existing_dir(
        project_root: &Path,
        candidate: &Path,
        label: &str,
    ) -> Result<PathBuf, PathGuardError> {
        Self::check_path_syntax(candidate, label, true)?;
        let canon_root = canon_clean(project_root, "project_root")?;
        let full = join_under_root(&canon_root, candidate);
        Self::check_path_syntax(&full, label, true)?;
        if strip_root_prefix(&full, &canon_root).is_none() {
            return Err(denied(format!("{label} must stay inside project_root")));
        }
        let meta = Self::check_no_symlinks_or_reparse(&full, label)?
            .ok_or_else(|| invalid(format!("{label} '{}' not found", candidate.display())))?;
        if !meta.is_dir() {
            return Err(invalid(format!(
                "{label} '{}' is not a dir",
                candidate.display()
            )));
        }
        let canon_dir = canon_clean(&full, label)?;
        verify_contained_segments(&canon_dir, &canon_root, label)?;
        Ok(canon_dir)
    }

    /// Resolves and validates a `promote --dest` target directory strictly inside `project_root`.
    pub fn resolve_contained_dest(
        project_root: &Path,
        dest_dir: &Path,
    ) -> Result<(PathBuf, PathBuf), PathGuardError> {
        const LABEL: &str = "promote destination";
        Self::check_path_syntax(dest_dir, LABEL, true)?;
        let canon_root = canon_clean(project_root, "project_root")?;
        let full = join_under_root(&canon_root, dest_dir);
        Self::check_path_syntax(&full, LABEL, true)?;

        let (deepest, _) = walk_existing_no_symlinks(&full, LABEL, true)?;
        let (ancestor, tail_idx, _) =
            deepest.ok_or_else(|| denied("promote dest has no ancestor inside project_root"))?;
        let canon_ancestor = canon_clean(&ancestor, "ancestor")?;
        verify_contained_segments(&canon_ancestor, &canon_root, LABEL)?;
        let comps: Vec<Component<'_>> = full.components().collect();
        let mut rebuilt = canon_ancestor;
        rebuilt.extend(&comps[tail_idx..]);
        Ok((canon_root, rebuilt))
    }

    /// Re-verifies containment and protected-segment invariants after `create_dir_all`.
    pub fn verify_post_create_contained(
        canon_root: &Path,
        dest_dir: &Path,
    ) -> Result<PathBuf, PathGuardError> {
        const LABEL: &str = "promote destination";
        Self::check_no_symlinks_or_reparse(dest_dir, LABEL)?;
        let canon_final = canon_clean(dest_dir, LABEL)?;
        verify_contained_segments(&canon_final, canon_root, LABEL)?;
        Ok(canon_final)
    }

    /// Reads a regular file strictly after verifying neither any ancestor nor the leaf
    /// is a symlink or Windows reparse point.
    pub fn read_regular_file_no_symlinks(
        path: &Path,
        label: &str,
        max_bytes: Option<u64>,
    ) -> Result<Vec<u8>, PathGuardError> {
        let meta = Self::check_no_symlinks_or_reparse(path, label)?
            .ok_or_else(|| invalid(format!("{label} '{}' not found", path.display())))?;
        if !meta.is_file() {
            return Err(invalid(format!(
                "{label} '{}' is not a file",
                path.display()
            )));
        }
        if max_bytes.is_some_and(|lim| meta.len() > lim) {
            return Err(invalid(format!(
                "{label} '{}' exceeds max size",
                path.display()
            )));
        }
        let mut file = fs::File::open(path)
            .map_err(|e| invalid(format!("open {label} '{}': {e}", path.display())))?;
        let mut buf = Vec::new();
        let res = match max_bytes {
            Some(lim) => file
                .by_ref()
                .take(lim.saturating_add(1))
                .read_to_end(&mut buf),
            None => file.read_to_end(&mut buf),
        };
        res.map_err(|e| invalid(format!("read {label} '{}': {e}", path.display())))?;
        if max_bytes.is_some_and(|lim| buf.len() as u64 > lim) {
            return Err(invalid(format!(
                "{label} '{}' exceeds max size",
                path.display()
            )));
        }
        Ok(buf)
    }

    /// Lists regular files directly inside `dir`, rejecting any symlink or reparse-point entry.
    pub fn list_regular_files_no_symlinks(
        dir: &Path,
        label: &str,
    ) -> Result<Vec<(PathBuf, u64)>, PathGuardError> {
        let mut files = Vec::new();
        let rd = fs::read_dir(dir)
            .map_err(|e| invalid(format!("failed to read '{}': {e}", dir.display())))?;
        for entry in rd {
            let path = entry
                .map_err(|e| invalid(format!("dir entry error: {e}")))?
                .path();
            let meta = fs::symlink_metadata(&path)
                .map_err(|e| invalid(format!("failed to stat '{}': {e}", path.display())))?;
            if Self::is_symlink_or_reparse(&meta) {
                return Err(denied(format!(
                    "{label} '{}' is a symlink or reparse point (refused)",
                    path.display()
                )));
            }
            if meta.is_file() {
                files.push((path, meta.len()));
            }
        }
        Ok(files)
    }
}

type WalkHit = (PathBuf, usize, fs::Metadata);

fn walk_existing_no_symlinks(
    abs: &Path,
    label: &str,
    require_dirs: bool,
) -> Result<(Option<WalkHit>, bool), PathGuardError> {
    let mut cur = PathBuf::new();
    let mut deepest: Option<WalkHit> = None;
    for (idx, comp) in abs.components().enumerate() {
        match comp {
            Component::Prefix(_) | Component::RootDir => cur.push(comp),
            Component::CurDir => {}
            Component::Normal(_) | Component::ParentDir => {
                cur.push(comp);
                #[cfg(target_os = "macos")]
                if matches!(cur.to_str(), Some("/var" | "/tmp")) {
                    continue;
                }
                match fs::symlink_metadata(&cur) {
                    Ok(m) if PathGuard::is_symlink_or_reparse(&m) => {
                        return Err(denied(format!(
                            "{label} traverses symlink or reparse point '{}'",
                            cur.display()
                        )));
                    }
                    Ok(m) if require_dirs && !m.is_dir() => {
                        return Err(invalid(format!(
                            "{label} component '{}' is not a directory",
                            cur.display()
                        )));
                    }
                    Ok(m) => deepest = Some((cur.clone(), idx + 1, m)),
                    Err(e) if e.kind() == ErrorKind::NotFound => return Ok((deepest, false)),
                    Err(e) => {
                        return Err(invalid(format!("inspect {label} '{}': {e}", cur.display())));
                    }
                }
            }
        }
    }
    Ok((deepest, true))
}

fn to_abs_no_canon(path: &Path) -> Result<PathBuf, PathGuardError> {
    let stripped = strip_verbatim_prefix(path);
    if stripped.is_absolute() {
        Ok(stripped)
    } else {
        Ok(env::current_dir()
            .map_err(|e| invalid(format!("cannot read current_dir: {e}")))?
            .join(stripped))
    }
}

fn join_under_root(canon_root: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        let stripped = strip_verbatim_prefix(path);
        #[cfg(target_os = "macos")]
        {
            let s = stripped.to_string_lossy();
            if s.starts_with("/tmp/")
                || s == "/tmp"
                || s.starts_with("/var/")
                || s == "/var"
                || s.starts_with("/etc/")
                || s == "/etc"
            {
                return PathBuf::from(format!("/private{s}"));
            }
        }
        stripped
    } else {
        canon_root.join(path)
    }
}

fn verify_contained_segments(
    canon_path: &Path,
    canon_root: &Path,
    label: &str,
) -> Result<(), PathGuardError> {
    let rel = strip_root_prefix(canon_path, canon_root)
        .ok_or_else(|| denied(format!("{label} must stay inside project_root")))?;
    if let Some(seg) = rel.iter().find(|s| {
        PathGuard::is_protected_repo_segment(s) || PathGuard::is_reserved_dos_device_segment(s)
    }) {
        return Err(denied(format!(
            "{label} targets disallowed segment '{seg}'"
        )));
    }
    Ok(())
}

fn is_device_namespace(raw: &str) -> bool {
    let b = raw.as_bytes();
    let ns = |x: &[u8; 3], y: &[u8; 3]| {
        b.len() >= 3
            && (&b[..3] == x || &b[..3] == y)
            && (b.len() == 3 || matches!(b[3], b'\\' | b'/'))
    };
    if ns(br"\\.", b"//.") {
        return true;
    }
    if ns(br"\\?", b"//?") {
        let is_unc =
            b.len() >= 8 && b[4..7].eq_ignore_ascii_case(b"UNC") && matches!(b[7], b'\\' | b'/');
        let is_drive = b.len() >= 6
            && b[4].is_ascii_alphabetic()
            && b[5] == b':'
            && (b.len() == 6 || matches!(b[6], b'\\' | b'/'));
        return !is_unc && !is_drive;
    }
    false
}

fn is_drive_relative(stripped: &str) -> bool {
    let b = stripped.as_bytes();
    b.len() >= 2
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && (b.len() == 2 || !matches!(b[2], b'\\' | b'/'))
}

fn remainder_after_prefix(stripped: &str) -> &str {
    let b = stripped.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        return &stripped[2..];
    }
    if let Some(after) = stripped
        .strip_prefix(r"\\")
        .or_else(|| stripped.strip_prefix("//"))
    {
        let mut parts = after.split(['\\', '/']).filter(|s| !s.is_empty());
        if let (Some(srv), Some(share)) = (parts.next(), parts.next()) {
            let s0 = stripped.find(srv).unwrap_or(2);
            let s1 = stripped[s0 + srv.len()..].find(share).unwrap_or(0);
            return &stripped[s0 + srv.len() + s1 + share.len()..];
        }
    }
    stripped
}

fn check_segments_safe(stripped: &str, label: &str) -> Result<(), PathGuardError> {
    for seg in remainder_after_prefix(stripped).split(['\\', '/']) {
        if matches!(seg, "" | "." | "..") {
            continue;
        }
        if PathGuard::is_reserved_dos_device_segment(seg) {
            return Err(denied(format!("{label} uses reserved DOS device '{seg}'")));
        }
        if PathGuard::is_protected_repo_segment(seg) {
            return Err(denied(format!(
                "{label} cannot target protected dir '{seg}'"
            )));
        }
    }
    Ok(())
}

fn check_deepest_ancestor_canonical(stripped: &Path, label: &str) -> Result<(), PathGuardError> {
    let Ok(abs) = to_abs_no_canon(stripped) else {
        return Ok(());
    };
    if let Some(anc) = abs
        .ancestors()
        .find(|a| !a.as_os_str().is_empty() && fs::symlink_metadata(a).is_ok())
    {
        if let Ok(canon) = fs::canonicalize(anc) {
            check_segments_safe(&strip_verbatim_prefix(&canon).to_string_lossy(), label)?;
        }
    }
    Ok(())
}

fn strip_root_prefix(path: &Path, root: &Path) -> Option<Vec<String>> {
    let (rc, pc): (Vec<_>, Vec<_>) = (root.components().collect(), path.components().collect());
    if pc.len() < rc.len() || !rc.iter().zip(pc.iter()).all(|(a, b)| components_eq(a, b)) {
        return None;
    }
    let mut rel = Vec::with_capacity(pc.len() - rc.len());
    for comp in &pc[rc.len()..] {
        match comp {
            Component::Normal(s) => rel.push(s.to_string_lossy().into_owned()),
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(rel)
}

fn components_eq(a: &Component<'_>, b: &Component<'_>) -> bool {
    if cfg!(windows) {
        a.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())
    } else {
        a == b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_protected_segments_and_reserved_dos_devices() {
        for bad in [
            ".git",
            ".GIT",
            ".git.",
            ".git.. ",
            ".sigillum",
            ".SIGILLUM. ",
        ] {
            assert!(PathGuard::is_protected_repo_segment(bad));
        }
        for ok in [".gitignore", ".github", ".bilanx", "tests", "corpus"] {
            assert!(!PathGuard::is_protected_repo_segment(ok));
        }
        for dev in [
            "CON",
            "con.txt",
            "CON .txt",
            "CONIN$",
            "conin$.bin",
            "CONOUT$",
            "CLOCK$",
            "PRN",
            "AUX",
            "NUL",
            "COM1",
            "com9.log",
            "LPT1",
            "LPT9 . ",
        ] {
            assert!(PathGuard::is_reserved_dos_device_segment(dev));
        }
        for ok in ["COM10", "LPT0", "console", "nullify", "div-001"] {
            assert!(!PathGuard::is_reserved_dos_device_segment(ok));
        }
    }
}
