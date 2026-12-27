//! Meta-Adversarial Review #2 regression tests for Bilanx:
//! - MR2-S-7 [P1]: Exclude ALL 19 shared suite tool-state dotdirs when computing
//!   ephemeral `git_tree` so clean repos with sibling tool stores always produce
//!   `git_tree == HEAD^{tree}` (never a deleted ghost tree OID), without mutating
//!   `.git/index` or `.git/objects/` and without colliding with `.git/info/exclude`.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use bilanx::git_exec::TrustedGit;
use bilanx::receipt::DivergenceReceipt;
use bilanx::velum::crypto::id_hex;
use bilanx::velum::os_tools::ToolLedgerState;

const SUITE_DOTDIRS: &[&str] = &[
    ".adsertio",
    ".atlas",
    ".bilanx",
    ".certum",
    ".chisel",
    ".coordinationhub",
    ".fabrica",
    ".legatus",
    ".libellus",
    ".limes",
    ".mem-harness",
    ".praxis",
    ".probatio",
    ".relatum",
    ".sigillum",
    ".stele-context",
    ".trammel",
    ".vigil",
    ".wikifier",
];

struct TempRepo(PathBuf);

impl TempRepo {
    fn new(tag: &str) -> Self {
        let dir = env::temp_dir().join(format!("bilanx-mr2-{tag}-{}", id_hex(6)));
        fs::create_dir_all(&dir).unwrap();
        run_git(&dir, &["init", "-q"]);
        run_git(&dir, &["config", "user.email", "mr2@bilanx.local"]);
        run_git(&dir, &["config", "user.name", "Bilanx MR2"]);
        Self(dir)
    }

    fn write(&self, rel: &str, content: &str) {
        let full = self.0.join(rel);
        if let Some(p) = full.parent() {
            fs::create_dir_all(p).unwrap();
        }
        fs::write(&full, content).unwrap();
    }

    fn commit_all(&self, msg: &str) {
        run_git(&self.0, &["add", "-A"]);
        run_git(&self.0, &["commit", "-q", "-m", msg]);
    }
}

impl Drop for TempRepo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run_git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new(TrustedGit::system_git().expect("trusted system git"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn list_object_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        if let Ok(rd) = fs::read_dir(&d) {
            for ent in rd.flatten() {
                let p = ent.path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    out.push(p);
                }
            }
        }
    }
    out.sort();
    out
}

#[test]
fn mr2_s_7_bilanx_excludes_all_19_suite_tool_state_dotdirs_from_git_tree() {
    let repo = TempRepo::new("s7");
    repo.write("src/lib.rs", "pub fn clean() -> u32 { 1 }\n");
    repo.write(".sigillum/spec-lock.manifest", "# sigillum-spec-lock-v1\n");
    repo.commit_all("init with tracked spec-lock");
    let head_tree = run_git(&repo.0, &["rev-parse", "HEAD^{tree}"]);

    // Add `.bilanx` and `.adsertio` to `.git/info/exclude` to verify zero exclude collision.
    let info_exclude = repo.0.join(".git/info/exclude");
    let mut existing = fs::read_to_string(&info_exclude).unwrap_or_default();
    existing.push_str("\n.bilanx\n.adsertio\n");
    fs::write(&info_exclude, existing).unwrap();

    // Populate untracked files inside all 19 shared suite tool-state dotdirs.
    for d in SUITE_DOTDIRS {
        repo.write(&format!("{d}/state.json"), "{\"ok\":true}\n");
    }

    let idx_before = fs::read(repo.0.join(".git/index")).unwrap();
    let objs_before = list_object_files(&repo.0.join(".git/objects"));

    let (commit, tree, ledger) = DivergenceReceipt::stamp_git_provenance(&repo.0);
    assert_eq!(
        ledger.status,
        ToolLedgerState::Pass,
        "evidence={}",
        ledger.evidence
    );
    assert!(commit.is_some());
    assert_eq!(
        tree.as_deref(),
        Some(head_tree.as_str()),
        "clean repo with untracked sibling tool stores must emit exact HEAD^{{tree}}"
    );

    // Zero mutation of `.git/index` and `.git/objects/`.
    assert_eq!(fs::read(repo.0.join(".git/index")).unwrap(), idx_before);
    assert_eq!(list_object_files(&repo.0.join(".git/objects")), objs_before);

    // Untracked non-tool-state source file MUST still change `git_tree`.
    repo.write("src/untracked.rs", "pub fn extra() -> u32 { 2 }\n");
    let (_, dirty_tree, dirty_ledger) = DivergenceReceipt::stamp_git_provenance(&repo.0);
    assert_eq!(dirty_ledger.status, ToolLedgerState::Pass);
    assert_ne!(
        dirty_tree.as_deref(),
        Some(head_tree.as_str()),
        "untracked source file must still produce a distinct git_tree"
    );
}

#[test]
fn cold_repo_readonly_and_absent_info_exclude_ignores_all_sibling_tool_stores() {
    let repo = TempRepo::new("cold-exclude");
    repo.write("src/lib.rs", "pub fn clean() -> u32 { 1 }\n");
    repo.commit_all("init");
    let head_tree = run_git(&repo.0, &["rev-parse", "HEAD^{tree}"]);

    // Make `.git/info/exclude` empty and read-only (`0444`), simulating `legatus wrap`.
    let info_exclude = repo.0.join(".git/info/exclude");
    fs::write(&info_exclude, "").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&info_exclude, fs::Permissions::from_mode(0o444)).unwrap();
    }
    #[cfg(not(unix))]
    {
        let mut perms = fs::metadata(&info_exclude).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&info_exclude, perms).unwrap();
    }

    for rel in [
        ".adsertio/claims/c1.md",
        ".libellus/notes/n1.md",
        ".swarmnotes/r1.md",
        ".swarmwork/w1.txt",
        ".wikifier_staging/wk_cache",
        ".hub/state.json",
        ".stele/idx",
        ".mnema/db",
        "_harness/ready.json",
        ".trammel",
    ] {
        repo.write(rel, "tool-state\n");
    }

    let (commit_ro, tree_ro, ledger_ro) = DivergenceReceipt::stamp_git_provenance(&repo.0);
    assert_eq!(
        ledger_ro.status,
        ToolLedgerState::Pass,
        "evidence={}",
        ledger_ro.evidence
    );
    assert!(commit_ro.is_some());
    assert_eq!(
        tree_ro.as_deref(),
        Some(head_tree.as_str()),
        "read-only empty .git/info/exclude must not let sibling tool stores pollute Bilanx git_tree"
    );

    // Restore writability, remove `.git/info/exclude`, and re-verify absent exclude behavior.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&info_exclude, fs::Permissions::from_mode(0o644)).unwrap();
    }
    #[cfg(not(unix))]
    {
        #[allow(clippy::permissions_set_readonly_false)]
        {
            let mut perms = fs::metadata(&info_exclude).unwrap().permissions();
            perms.set_readonly(false);
            fs::set_permissions(&info_exclude, perms).unwrap();
        }
    }
    fs::remove_file(&info_exclude).unwrap();

    let (_, tree_absent, ledger_absent) = DivergenceReceipt::stamp_git_provenance(&repo.0);
    assert_eq!(
        ledger_absent.status,
        ToolLedgerState::Pass,
        "evidence={}",
        ledger_absent.evidence
    );
    assert_eq!(
        tree_absent.as_deref(),
        Some(head_tree.as_str()),
        "absent .git/info/exclude must not let sibling tool stores pollute Bilanx git_tree"
    );

    // Real untracked source file MUST still change `git_tree`.
    repo.write("src/extra.rs", "pub fn extra() -> u32 { 2 }\n");
    let (_, dirty_tree, dirty_ledger) = DivergenceReceipt::stamp_git_provenance(&repo.0);
    assert_eq!(dirty_ledger.status, ToolLedgerState::Pass);
    assert_ne!(
        dirty_tree.as_deref(),
        Some(head_tree.as_str()),
        "real untracked source file src/extra.rs must change Bilanx git_tree"
    );
}
