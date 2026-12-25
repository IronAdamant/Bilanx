//! Combined Suite #2 (`C2-E2E-1`) regression tests for Bilanx:
//! prove `bilanx run` preserves safe non-executable Windows `core.autocrlf` from
//! trusted `<GitInstallDir>/etc/gitconfig` when local `.git/config` does not set
//! it, emits exact `HEAD^{tree}` on standard Git-for-Windows CRLF checkouts even
//! after mtime touches (and in linked worktrees), respects local `core.autocrlf=false`,
//! refuses symlink/reparse `etc/gitconfig`, and keeps `C1-RT-4` `core.fsmonitor` blocked.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::Duration;

use bilanx::git_exec::TrustedGit;
use bilanx::velum::crypto::id_hex;
use bilanx::velum::json::JsonValue;

const BILANX: &str = env!("CARGO_BIN_EXE_bilanx");

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let dir = env::temp_dir().join(format!("bilanx-c2-{prefix}-{}", id_hex(6)));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn git_system(dir: &Path, args: &[&str]) -> Output {
    let git = TrustedGit::system_git().expect("trusted OS git");
    let global = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let out = Command::new(&git)
        .args(["-c", "core.fsmonitor=false"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", global)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

fn git_stdout(dir: &Path, args: &[&str]) -> String {
    String::from_utf8_lossy(&git_system(dir, args).stdout)
        .trim()
        .to_string()
}

fn write_file(dir: &Path, rel: &str, bytes: &[u8]) {
    let p = dir.join(rel);
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(p, bytes).unwrap();
}

fn compile_echo_bin(dir: &Path) -> PathBuf {
    let rs = dir.join("echo_c2.rs");
    fs::write(
        &rs,
        "use std::io::{self,Read,Write}; fn main(){let mut b=Vec::new(); io::stdin().read_to_end(&mut b).unwrap(); io::stdout().write_all(&b).unwrap();}",
    )
    .unwrap();
    let ext = if cfg!(windows) { ".exe" } else { "" };
    let bin = dir.join(format!("echo_c2{ext}"));
    let mut cmd = Command::new("rustc");
    cmd.args(["--edition=2021", "-C", "debuginfo=0"]);
    if cfg!(all(windows, target_env = "gnu")) {
        cmd.args(["-C", "link-self-contained=yes"]);
    }
    assert!(cmd.arg("-o").arg(&bin).arg(&rs).status().unwrap().success());
    bin
}

fn make_dir_link(target: &Path, link: &Path) -> bool {
    #[cfg(windows)]
    {
        Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &link.to_string_lossy(),
                &target.to_string_lossy(),
            ])
            .output()
            .is_ok_and(|o| o.status.success())
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
}

fn remove_dir_link(link: &Path) {
    #[cfg(windows)]
    let _ = fs::remove_dir(link);
    #[cfg(unix)]
    let _ = fs::remove_file(link);
}

fn run_bilanx_run(
    repo: &Path,
    store: &Path,
    echo_q: &str,
    extra_env: &[(&str, &str)],
) -> JsonValue {
    let mut cmd = Command::new(BILANX);
    cmd.args([
        "run",
        "--json",
        "--project-root",
        &repo.to_string_lossy(),
        "--store-dir",
        &store.to_string_lossy(),
        "--ref-cmd",
        echo_q,
        "--target-cmd",
        echo_q,
        "--cases",
        "1",
    ])
    .stdin(Stdio::null());
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("spawn bilanx run");
    assert!(
        out.status.success(),
        "bilanx run failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    JsonValue::parse(&String::from_utf8_lossy(&out.stdout)).expect("valid receipt json")
}

#[test]
fn c2_e2e_1_pure_rust_parser_and_reparse_safe_system_gitconfig_lookup() {
    let cfg = "\u{feff}[filter \"lfs\"]\n\tclean = git-lfs clean\n[core \"sub\"]\n\tautocrlf = false\n[Core]\n\t# comment\n\tautocrlf = \"input\" ; trailing\n\tautocrlf = true # last wins\n[branch \"main\"]\n\tautocrlf = false\n";
    assert_eq!(TrustedGit::parse_core_autocrlf(cfg), Some("true"));
    assert_eq!(
        TrustedGit::parse_core_autocrlf("[core] autocrlf = input\n"),
        Some("input")
    );
    assert_eq!(
        TrustedGit::parse_core_autocrlf("[core]\n\tautocrlf = 0\n"),
        Some("false")
    );
    assert_eq!(
        TrustedGit::parse_core_autocrlf("[core]\n\tautocrlf\n"),
        Some("true")
    );
    assert_eq!(
        TrustedGit::parse_core_autocrlf("[core]\n\tautocrlf = invalid\n"),
        None
    );

    // Regular fake Git install dir -> reads <root>/etc/gitconfig cleanly.
    let ok_tmp = TempDir::new("sys-ok");
    let fake_git = ok_tmp.path().join("Git").join("cmd").join("git.exe");
    write_file(ok_tmp.path(), "Git/cmd/git.exe", b"stub");
    write_file(
        ok_tmp.path(),
        "Git/etc/gitconfig",
        b"[core]\n\tautocrlf = true\n",
    );
    assert_eq!(
        TrustedGit::system_autocrlf_from_git_bin(&fake_git),
        Some("true")
    );

    // Junction / symlink `etc` dir MUST be refused.
    let evil_etc = TempDir::new("evil-etc");
    write_file(
        evil_etc.path(),
        "gitconfig",
        b"[core]\n\tautocrlf = input\n",
    );
    let junc_tmp = TempDir::new("sys-junc");
    let junc_git = junc_tmp.path().join("Git").join("cmd").join("git.exe");
    write_file(junc_tmp.path(), "Git/cmd/git.exe", b"stub");
    let etc_link = junc_tmp.path().join("Git").join("etc");
    assert!(make_dir_link(evil_etc.path(), &etc_link));
    assert_eq!(
        TrustedGit::system_autocrlf_from_git_bin(&junc_git),
        None,
        "symlink/junction etc dir must be refused"
    );
    remove_dir_link(&etc_link);
}

#[test]
fn c2_e2e_1_windows_crlf_clean_checkout_and_mtime_touch_match_head_tree() {
    let tmp = TempDir::new("crlf-e2e");
    let echo = compile_echo_bin(tmp.path());
    let echo_q = format!("\"{}\"", echo.display());

    // 1. Standard Git-for-Windows checkout without local core.autocrlf=false.
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    git_system(&repo, &["init", "-q", "-b", "main"]);
    git_system(&repo, &["config", "user.email", "c2@example.invalid"]);
    git_system(&repo, &["config", "user.name", "Bilanx C2"]);
    assert!(!TrustedGit::local_repo_sets_autocrlf(&repo));

    write_file(
        &repo,
        "Cargo.toml",
        b"[package]\nname = \"bilanx_c2\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write_file(
        &repo,
        "src/lib.rs",
        b"pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n",
    );
    write_file(
        &repo,
        "tests/t.rs",
        b"#[test]\nfn ok() {\n    assert_eq!(2 + 2, 4);\n}\n",
    );
    git_system(&repo, &["add", "."]);
    git_system(&repo, &["commit", "-q", "-m", "init"]);

    for rel in ["Cargo.toml", "src/lib.rs", "tests/t.rs"] {
        fs::remove_file(repo.join(rel)).unwrap();
    }
    git_system(&repo, &["checkout", "--", "."]);
    assert_eq!(git_stdout(&repo, &["status", "--porcelain"]), "");
    let head_tree = git_stdout(&repo, &["rev-parse", "HEAD^{tree}"]);

    // Touch mtimes with identical bytes so git must re-hash working-tree files.
    thread::sleep(Duration::from_millis(25));
    for rel in ["Cargo.toml", "src/lib.rs", "tests/t.rs"] {
        let p = repo.join(rel);
        let bytes = fs::read(&p).unwrap();
        #[cfg(windows)]
        if let Some("true") = TrustedGit::system_git()
            .as_deref()
            .and_then(TrustedGit::system_autocrlf_from_git_bin)
        {
            assert!(
                bytes.windows(2).any(|w| w == b"\r\n"),
                "expected CRLF checkout on Windows for {rel}"
            );
        }
        fs::write(&p, &bytes).unwrap();
    }

    // Also plant an env fsmonitor hijack to prove C1-RT-4 stays intact alongside C2-E2E-1.
    let canary = tmp.path().join("fsmon_canary.txt");
    let fsmon_payload = format!(
        "sh -c 'echo HIT > {}'",
        canary.to_string_lossy().replace('\\', "/")
    );
    let store1 = tmp.path().join("store1");
    let rec1 = run_bilanx_run(
        &repo,
        &store1,
        &echo_q,
        &[
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", "core.fsmonitor"),
            ("GIT_CONFIG_VALUE_0", &fsmon_payload),
        ],
    );
    assert_eq!(rec1.get("status").and_then(JsonValue::as_str), Some("pass"));
    assert_eq!(
        rec1.get("git_tree").and_then(JsonValue::as_str),
        Some(head_tree.as_str()),
        "bilanx run emitted wrong git_tree after CRLF mtime touch: {rec1:?}"
    );
    assert!(!canary.exists(), "GIT_CONFIG_COUNT fsmonitor executed!");

    // 2. Linked worktree of the CRLF repo after mtime touch MUST emit exact HEAD^{tree}.
    let wt = tmp.path().join("wt1");
    git_system(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "wt-c2",
            &wt.to_string_lossy(),
        ],
    );
    assert!(!TrustedGit::local_repo_sets_autocrlf(&wt));
    thread::sleep(Duration::from_millis(25));
    let wt_lib = wt.join("src/lib.rs");
    let wt_bytes = fs::read(&wt_lib).unwrap();
    fs::write(&wt_lib, &wt_bytes).unwrap();
    let store2 = tmp.path().join("store2");
    let rec2 = run_bilanx_run(&wt, &store2, &echo_q, &[]);
    assert_eq!(
        rec2.get("git_tree").and_then(JsonValue::as_str),
        Some(head_tree.as_str()),
        "linked worktree emitted wrong git_tree: {rec2:?}"
    );

    // 3. Repo with local `core.autocrlf = false` (and its linked worktree) MUST preserve local config.
    let local_false = tmp.path().join("repo-local-false");
    fs::create_dir_all(&local_false).unwrap();
    git_system(&local_false, &["init", "-q", "-b", "main"]);
    git_system(
        &local_false,
        &["config", "user.email", "c2@example.invalid"],
    );
    git_system(&local_false, &["config", "user.name", "Bilanx C2"]);
    git_system(&local_false, &["config", "core.autocrlf", "false"]);
    write_file(
        &local_false,
        "src/raw.rs",
        b"pub fn x() -> i32 {\r\n    7\r\n}\r\n",
    );
    git_system(&local_false, &["add", "."]);
    git_system(&local_false, &["commit", "-q", "-m", "raw crlf"]);
    let false_tree = git_stdout(&local_false, &["rev-parse", "HEAD^{tree}"]);
    assert!(TrustedGit::local_repo_sets_autocrlf(&local_false));

    thread::sleep(Duration::from_millis(25));
    let raw_p = local_false.join("src/raw.rs");
    let raw_bytes = fs::read(&raw_p).unwrap();
    fs::write(&raw_p, &raw_bytes).unwrap();
    let store3 = tmp.path().join("store3");
    let rec3 = run_bilanx_run(&local_false, &store3, &echo_q, &[]);
    assert_eq!(
        rec3.get("git_tree").and_then(JsonValue::as_str),
        Some(false_tree.as_str()),
        "local core.autocrlf=false must not be overridden: {rec3:?}"
    );

    let wt_false = tmp.path().join("wt-local-false");
    git_system(
        &local_false,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "wt-false",
            &wt_false.to_string_lossy(),
        ],
    );
    assert!(
        TrustedGit::local_repo_sets_autocrlf(&wt_false),
        "linked worktree must honor commondir/config core.autocrlf=false"
    );
    let store4 = tmp.path().join("store4");
    let rec4 = run_bilanx_run(&wt_false, &store4, &echo_q, &[]);
    assert_eq!(
        rec4.get("git_tree").and_then(JsonValue::as_str),
        Some(false_tree.as_str()),
        "linked worktree with commondir core.autocrlf=false emitted wrong git_tree: {rec4:?}"
    );
}
