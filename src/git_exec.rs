//! Trusted OS `git` binary resolution and scrubbed execution (`TrustedGit`).
//!
//! First-principles invariant: Bilanx's provenance stamper (`DivergenceReceipt`) and
//! readiness probe (`AdapterProbe`) MUST NEVER execute a spoofed `git.cmd`/`git.bat`
//! from `PATH` and MUST NEVER honor attacker-controlled `GIT_*` environment variables
//! (`GIT_CONFIG_COUNT` -> `core.fsmonitor`, `GIT_CONFIG_GLOBAL`, `GIT_DIR`, etc.) or
//! repo-local `core.fsmonitor` hooks.
//!
//! Pure-`std`, `#![forbid(unsafe_code)]`. Resolves the OS `git` binary strictly from
//! fixed trusted system locations, delegates execution to `velum::os_tools::run_with_deadline`
//! (which executes `Command::env_clear()`, scrubbing every `GIT_*` variable case-insensitively),
//! pins `PATH` to trusted OS directories, disables system/global git config, and prepends
//! `-c core.fsmonitor=false`.

use std::env;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use crate::velum::os_tools::{run_with_deadline, OsToolError, ToolLedgerState, ToolOutput};
use crate::velum::root::strip_verbatim_prefix;

/// Single domain entry point for trusted OS `git` discovery, probing, and execution.
#[derive(Debug, Clone, Copy, Default)]
pub struct TrustedGit;

impl TrustedGit {
    /// Locate the trusted OS `git` binary strictly from fixed system locations (never `PATH`).
    pub fn system_git() -> Option<PathBuf> {
        #[cfg(windows)]
        {
            let drive = trusted_windows_drive()?;
            let candidates = [
                format!(r"{drive}\Program Files\Git\cmd\git.exe"),
                format!(r"{drive}\Program Files\Git\mingw64\bin\git.exe"),
                format!(r"{drive}\Program Files\Git\bin\git.exe"),
                format!(r"{drive}\Program Files (x86)\Git\cmd\git.exe"),
                format!(r"{drive}\Program Files (x86)\Git\bin\git.exe"),
            ];
            candidates
                .into_iter()
                .map(PathBuf::from)
                .find(|cand| is_trusted_windows_file(cand))
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            const CANDIDATES: &[&str] = &[
                "/usr/bin/git",
                "/bin/git",
                "/usr/local/bin/git",
                "/opt/homebrew/bin/git",
                "/run/current-system/sw/bin/git",
            ];
            for cand in CANDIDATES {
                let path = Path::new(cand);
                if let Ok(meta) = fs::metadata(path) {
                    if meta.is_file()
                        && meta.uid() == 0
                        && (meta.mode() & 0o022) == 0
                        && (meta.mode() & 0o111) != 0
                    {
                        return Some(path.to_path_buf());
                    }
                }
            }
            None
        }
        #[cfg(not(any(windows, unix)))]
        {
            None
        }
    }

    /// Probes whether the trusted OS `git` binary is installed (never consulting `PATH`).
    pub fn probe() -> ToolLedgerState {
        if Self::system_git().is_some() {
            ToolLedgerState::Pass
        } else {
            ToolLedgerState::NotInstalled
        }
    }

    /// Runs `git -c core.fsmonitor=false <args...>` via the trusted OS binary with a cleared
    /// environment, pinned trusted `PATH`, `GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL=NUL`/`/dev/null`,
    /// safe Windows `core.autocrlf` preservation when unset locally, and bounded wall-clock timeout.
    /// `sandbox_env` may supply ONLY isolated temp-sandbox vars (`GIT_INDEX_FILE`,
    /// `GIT_OBJECT_DIRECTORY`, `GIT_ALTERNATE_OBJECT_DIRECTORIES`).
    pub fn run(
        args: &[&str],
        timeout: Duration,
        max_output: usize,
        sandbox_env: &[(&str, &str)],
    ) -> Result<ToolOutput, OsToolError> {
        let inferred_repo = dash_c_repo(args);
        Self::run_inner(inferred_repo, args, timeout, max_output, sandbox_env)
    }

    /// Runs `git` scoped to `repo_root`, preserving safe non-executable Windows `core.autocrlf`
    /// from trusted `<GitInstallDir>/etc/gitconfig` when local `.git/config` does not override it.
    pub fn run_in_repo(
        repo_root: &Path,
        args: &[&str],
        timeout: Duration,
        max_output: usize,
        sandbox_env: &[(&str, &str)],
    ) -> Result<ToolOutput, OsToolError> {
        Self::run_inner(Some(repo_root), args, timeout, max_output, sandbox_env)
    }

    fn run_inner(
        repo_root: Option<&Path>,
        args: &[&str],
        timeout: Duration,
        max_output: usize,
        sandbox_env: &[(&str, &str)],
    ) -> Result<ToolOutput, OsToolError> {
        let git = Self::system_git().ok_or_else(|| {
            OsToolError::new(
                ToolLedgerState::NotInstalled,
                "trusted OS git binary not found at fixed system paths",
            )
        })?;
        let git_str = strip_verbatim_prefix(&git).to_string_lossy().into_owned();

        let mut full_args: Vec<&str> = Vec::with_capacity(args.len() + 8);
        full_args.extend_from_slice(&[
            "-c",
            "core.fsmonitor=false",
            "-c",
            "gc.auto=0",
            "-c",
            "maintenance.auto=false",
        ]);
        if let Some(autocrlf_arg) = effective_windows_autocrlf_arg(repo_root, &git) {
            full_args.push("-c");
            full_args.push(autocrlf_arg);
        }
        full_args.extend_from_slice(args);

        let mut env_owned = build_scrubbed_git_env(&git);
        for &(k, v) in sandbox_env {
            if matches!(
                k,
                "GIT_INDEX_FILE" | "GIT_OBJECT_DIRECTORY" | "GIT_ALTERNATE_OBJECT_DIRECTORIES"
            ) {
                env_owned.push((k.to_string(), v.to_string()));
            }
        }
        let env_refs: Vec<(&str, &str)> = env_owned
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();

        // `run_with_deadline` calls `Command::env_clear()` first (removing every `GIT_*`
        // variable case-insensitively) and applies only our explicit `env_refs`.
        run_with_deadline(&git_str, &full_args, None, timeout, max_output, &env_refs)
    }

    /// Parses `core.autocrlf` (`true` | `false` | `input`) from Git INI config text.
    /// Honors last-definition-wins semantics within `[core]` (case-insensitive) and ignores
    /// subsections (`[core "sub"]`), comments (`#`/`;`), and non-`autocrlf` keys.
    pub fn parse_core_autocrlf(text: &str) -> Option<&'static str> {
        let mut in_core = false;
        let mut found: Option<&'static str> = None;
        let body = text.strip_prefix('\u{feff}').unwrap_or(text);
        for raw_line in body.lines() {
            let mut line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if let Some(after_open) = line.strip_prefix('[') {
                let Some(close) = after_open.find(']') else {
                    continue;
                };
                in_core = after_open[..close].trim().eq_ignore_ascii_case("core");
                line = after_open[close + 1..].trim();
                if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                    continue;
                }
            }
            if !in_core {
                continue;
            }
            let (key, raw_val) = match line.split_once('=') {
                Some((k, v)) => (k.trim(), Some(v)),
                None => (strip_ini_comment(line).trim(), None),
            };
            if !key.eq_ignore_ascii_case("autocrlf") {
                continue;
            }
            let val = match raw_val {
                None => "true".to_string(),
                Some(v) => unquote_ini_value(v),
            };
            match val.to_ascii_lowercase().as_str() {
                "true" | "yes" | "on" | "1" => found = Some("true"),
                "false" | "no" | "off" | "0" => found = Some("false"),
                "input" => found = Some("input"),
                _ => {}
            }
        }
        found
    }

    /// Returns `true` when the repository's local `.git/config` (resolving linked worktree
    /// `.git` file `gitdir:` + `commondir`, and `config.worktree`) explicitly sets `core.autocrlf`.
    pub fn local_repo_sets_autocrlf(repo_root: &Path) -> bool {
        let abs = if repo_root.is_absolute() {
            strip_verbatim_prefix(repo_root)
        } else {
            env::current_dir()
                .map(|cwd| strip_verbatim_prefix(&cwd.join(repo_root)))
                .unwrap_or_else(|_| repo_root.to_path_buf())
        };
        let mut dir = abs;
        let gitdir = loop {
            let dot = dir.join(".git");
            if let Ok(meta) = fs::symlink_metadata(&dot) {
                if is_reparse_or_symlink(&meta) {
                    return false;
                }
                if meta.is_dir() {
                    break dot;
                }
                if meta.is_file() {
                    let Some(text) = read_bounded_non_reparse(&dot) else {
                        return false;
                    };
                    let Some(target) = text.trim().strip_prefix("gitdir:").map(str::trim) else {
                        return false;
                    };
                    let p = PathBuf::from(target);
                    break if p.is_absolute() { p } else { dir.join(p) };
                }
            }
            let Some(parent) = dir.parent() else {
                return false;
            };
            dir = parent.to_path_buf();
        };
        if fs::symlink_metadata(&gitdir).is_ok_and(|m| is_reparse_or_symlink(&m)) {
            return false;
        }
        let commondir = read_bounded_non_reparse(&gitdir.join("commondir"))
            .map(|c| {
                let p = PathBuf::from(c.trim());
                if p.is_absolute() {
                    p
                } else {
                    gitdir.join(p)
                }
            })
            .unwrap_or_else(|| gitdir.clone());
        if fs::symlink_metadata(&commondir).is_ok_and(|m| is_reparse_or_symlink(&m)) {
            return false;
        }
        let mut configs = vec![commondir.join("config")];
        if gitdir != commondir {
            configs.push(gitdir.join("config.worktree"));
            configs.push(gitdir.join("config"));
        }
        configs.iter().any(|cfg| {
            read_bounded_non_reparse(cfg)
                .is_some_and(|text| Self::parse_core_autocrlf(&text).is_some())
        })
    }

    /// Walks up from a trusted `git` binary (refusing symlinks/reparse points on every path
    /// component) to read ONLY `[core] autocrlf` (`true`/`false`/`input`) from trusted
    /// `<GitInstallDir>/etc/gitconfig`.
    pub fn system_autocrlf_from_git_bin(git_bin: &Path) -> Option<&'static str> {
        let mut cur = git_bin.parent()?;
        for _ in 0..3 {
            let name = cur.file_name().and_then(|n| n.to_str())?;
            if name.eq_ignore_ascii_case("program files")
                || name.eq_ignore_ascii_case("program files (x86)")
                || name.eq_ignore_ascii_case("windows")
            {
                break;
            }
            let cand = cur.join("etc").join("gitconfig");
            if is_trusted_non_reparse_file(&cand) {
                if let Some(val) =
                    read_bounded_non_reparse(&cand).and_then(|t| Self::parse_core_autocrlf(&t))
                {
                    return Some(val);
                }
            }
            cur = cur.parent()?;
        }
        None
    }
}

fn dash_c_repo<'a>(args: &'a [&'a str]) -> Option<&'a Path> {
    let mut iter = args.iter();
    while let Some(&arg) = iter.next() {
        if arg == "-C" {
            return iter.next().map(Path::new);
        }
        if arg == "--" {
            break;
        }
    }
    None
}

fn effective_windows_autocrlf_arg(
    repo_root: Option<&Path>,
    git_bin: &Path,
) -> Option<&'static str> {
    #[cfg(windows)]
    {
        let root = repo_root?;
        if TrustedGit::local_repo_sets_autocrlf(root) {
            return None;
        }
        match TrustedGit::system_autocrlf_from_git_bin(git_bin)? {
            "true" => Some("core.autocrlf=true"),
            "false" => Some("core.autocrlf=false"),
            "input" => Some("core.autocrlf=input"),
            _ => None,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (repo_root, git_bin);
        None
    }
}

fn strip_ini_comment(s: &str) -> &str {
    let (mut in_quotes, mut escaped) = (false, false);
    for (i, ch) in s.char_indices() {
        if escaped {
            escaped = false;
        } else if ch == '\\' && in_quotes {
            escaped = true;
        } else if ch == '"' {
            in_quotes = !in_quotes;
        } else if !in_quotes && (ch == '#' || ch == ';') {
            return &s[..i];
        }
    }
    s
}

fn unquote_ini_value(raw: &str) -> String {
    let trimmed = strip_ini_comment(raw).trim();
    let mut out = String::with_capacity(trimmed.len());
    let (mut in_quotes, mut escaped) = (false, false);
    for ch in trimmed.chars() {
        if escaped {
            out.push(ch);
            escaped = false;
        } else if ch == '\\' && in_quotes {
            escaped = true;
        } else if ch == '"' {
            in_quotes = !in_quotes;
        } else {
            out.push(ch);
        }
    }
    out.trim().to_string()
}

fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        is_symlink_or_reparse(meta)
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn read_bounded_non_reparse(path: &Path) -> Option<String> {
    const MAX_GITCONFIG_BYTES: u64 = 256 * 1024;
    let meta = fs::symlink_metadata(path).ok()?;
    if is_reparse_or_symlink(&meta) || !meta.is_file() || meta.len() > MAX_GITCONFIG_BYTES {
        return None;
    }
    fs::read_to_string(path).ok()
}

fn is_trusted_non_reparse_file(path: &Path) -> bool {
    let plain = strip_verbatim_prefix(path);
    let mut cur = PathBuf::new();
    for comp in plain.components() {
        cur.push(comp.as_os_str());
        if matches!(comp, Component::Prefix(_) | Component::RootDir) {
            continue;
        }
        #[cfg(target_os = "macos")]
        if matches!(cur.to_str(), Some("/var" | "/tmp" | "/etc")) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&cur) else {
            return false;
        };
        if is_reparse_or_symlink(&meta) {
            return false;
        }
    }
    fs::symlink_metadata(&plain)
        .map(|m| !is_reparse_or_symlink(&m) && m.is_file())
        .unwrap_or(false)
}

fn build_scrubbed_git_env(git_bin: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    out.push(("PATH".to_string(), trusted_path_string(git_bin)));
    #[cfg(windows)]
    if let Some(drive) = trusted_windows_drive() {
        out.push(("SystemRoot".to_string(), format!(r"{drive}\Windows")));
    }
    for key in ["TEMP", "TMP", "TMPDIR", "LANG", "LC_ALL"] {
        if let Ok(val) = env::var(key) {
            if !val.is_empty() {
                out.push((key.to_string(), val));
            }
        }
    }
    out.push(("GIT_OPTIONAL_LOCKS".to_string(), "0".to_string()));
    out.push(("GIT_TERMINAL_PROMPT".to_string(), "0".to_string()));
    out.push(("GIT_CONFIG_NOSYSTEM".to_string(), "1".to_string()));
    out.push(("GIT_CONFIG_GLOBAL".to_string(), null_device().to_string()));
    out
}

fn trusted_path_string(git_bin: &Path) -> String {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(parent) = git_bin.parent() {
        dirs.push(strip_verbatim_prefix(parent));
    }
    #[cfg(windows)]
    if let Some(drive) = trusted_windows_drive() {
        dirs.push(PathBuf::from(format!(r"{drive}\Windows\System32")));
    }
    #[cfg(not(windows))]
    {
        dirs.push(PathBuf::from("/usr/bin"));
        dirs.push(PathBuf::from("/bin"));
    }
    env::join_paths(dirs)
        .ok()
        .and_then(|s| s.into_string().ok())
        .unwrap_or_default()
}

const fn null_device() -> &'static str {
    #[cfg(windows)]
    {
        "NUL"
    }
    #[cfg(not(windows))]
    {
        "/dev/null"
    }
}

#[cfg(windows)]
fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

#[cfg(windows)]
fn trusted_windows_drive() -> Option<String> {
    if is_trusted_windows_file(Path::new(r"C:\Windows\System32\ntdll.dll")) {
        return Some("C:".to_string());
    }
    let sys_root = env::var_os("SystemRoot")?;
    let s = sys_root.to_str()?;
    let b = s.as_bytes();
    if b.len() >= 3
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && matches!(b[2], b'\\' | b'/')
        && !s.contains("..")
    {
        let drive = format!("{}:", (b[0] as char).to_ascii_uppercase());
        let probe = format!(r"{drive}\Windows\System32\ntdll.dll");
        if is_trusted_windows_file(Path::new(&probe)) {
            return Some(drive);
        }
    }
    None
}

#[cfg(windows)]
fn is_trusted_windows_file(path: &Path) -> bool {
    is_trusted_non_reparse_file(path)
}
