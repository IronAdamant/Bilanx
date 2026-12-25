//! C1-RT-4 regression tests: prove Bilanx scrubs `GIT_*` env vars
//! (`GIT_CONFIG_COUNT` -> `core.fsmonitor`), disables system/global git configs,
//! passes `-c core.fsmonitor=false`, and resolves trusted OS `git` (never `PATH` `git.cmd`).

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use bilanx::git_exec::TrustedGit;
use bilanx::velum::crypto::id_hex;
use bilanx::velum::json::JsonValue;

const BILANX: &str = env!("CARGO_BIN_EXE_bilanx");

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let dir = env::temp_dir().join(format!("bilanx-c1-rt4-{prefix}-{}", id_hex(6)));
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

fn posix_path(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

fn compile_echo_bin(dir: &Path) -> PathBuf {
    let rs = dir.join("echo_c1.rs");
    fs::write(
        &rs,
        "use std::io::{self,Read,Write}; fn main(){let mut b=Vec::new(); io::stdin().read_to_end(&mut b).unwrap(); io::stdout().write_all(&b).unwrap();}",
    )
    .unwrap();
    let ext = if cfg!(windows) { ".exe" } else { "" };
    let bin = dir.join(format!("echo_c1{ext}"));
    let mut cmd = Command::new("rustc");
    cmd.args(["--edition=2021", "-C", "debuginfo=0"]);
    if cfg!(all(windows, target_env = "gnu")) {
        cmd.args(["-C", "link-self-contained=yes"]);
    }
    assert!(cmd.arg("-o").arg(&bin).arg(&rs).status().unwrap().success());
    bin
}

fn plant_fake_git(dir: &Path, canary: &Path) {
    #[cfg(windows)]
    {
        let script = format!(
            "@echo off\r\necho SPOOFED > \"{}\"\r\nexit /b 99\r\n",
            canary.display()
        );
        fs::write(dir.join("git.cmd"), &script).unwrap();
        fs::write(dir.join("git.bat"), &script).unwrap();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("git");
        let script = format!(
            "#!/bin/sh\necho SPOOFED > '{}'\nexit 99\n",
            posix_path(canary)
        );
        fs::write(&path, script).unwrap();
        let mut perms = fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&path, perms).unwrap();
    }
}

#[test]
fn c1_rt4_git_config_count_fsmonitor_and_path_spoof_never_execute() {
    let git = TrustedGit::system_git().expect("TrustedGit::system_git must resolve OS git");
    assert!(git.is_absolute() && git.is_file());

    let tmp = TempDir::new("scrub");
    let repo = tmp.path().join("repo");
    let store = tmp.path().join("store");
    let fakebin = tmp.path().join("fakebin");
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&fakebin).unwrap();

    for args in [
        &["init", "-q"][..],
        &["config", "user.name", "Bilanx C1"][..],
        &["config", "user.email", "c1@example.invalid"][..],
    ] {
        let st = Command::new(&git)
            .arg("-C")
            .arg(&repo)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .status()
            .expect("git init");
        assert!(st.success());
    }
    fs::write(repo.join("sample.txt"), "hello\n").unwrap();

    let canary_env = tmp.path().join("canary_env.txt");
    let canary_global = tmp.path().join("canary_global.txt");
    let canary_local = tmp.path().join("canary_local.txt");
    let canary_path = tmp.path().join("canary_path.txt");

    let evil_gitconfig = tmp.path().join("evil.gitconfig");
    fs::write(
        &evil_gitconfig,
        format!(
            "[core]\n\tfsmonitor = sh -c 'echo GLOBAL > {}'\n",
            posix_path(&canary_global)
        ),
    )
    .unwrap();

    // Plant hostile repo-local `core.fsmonitor` in `.git/config`.
    let mut cfg = fs::read_to_string(repo.join(".git/config")).unwrap();
    cfg.push_str(&format!(
        "\n[core]\n\tfsmonitor = sh -c 'echo LOCAL > {}'\n",
        posix_path(&canary_local)
    ));
    fs::write(repo.join(".git/config"), cfg).unwrap();

    plant_fake_git(&fakebin, &canary_path);
    let orig_path = env::var_os("PATH").unwrap_or_default();
    let mut path_entries = vec![fakebin];
    path_entries.extend(env::split_paths(&orig_path));
    let poisoned_path = env::join_paths(path_entries).unwrap();

    let echo = compile_echo_bin(tmp.path());
    let echo_q = format!("\"{}\"", echo.display());
    let repo_s = repo.to_string_lossy().into_owned();
    let store_s = store.to_string_lossy().into_owned();
    let env_payload = format!("sh -c 'echo ENV > {}'", posix_path(&canary_env));

    // 1. `bilanx run` exercises `stamp_git_provenance` (`rev-parse`, `rm`, `add -A`, `write-tree`).
    let out1 = Command::new(BILANX)
        .args([
            "run",
            "--json",
            "--project-root",
            &repo_s,
            "--store-dir",
            &store_s,
            "--ref-cmd",
            &echo_q,
            "--target-cmd",
            &echo_q,
            "--cases",
            "1",
        ])
        .env("PATH", &poisoned_path)
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "core.fsmonitor")
        .env("GIT_CONFIG_VALUE_0", &env_payload)
        .env("GIT_CONFIG_GLOBAL", &evil_gitconfig)
        .stdin(Stdio::null())
        .output()
        .expect("run bilanx run");
    assert!(
        out1.status.success(),
        "bilanx run failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out1.stdout),
        String::from_utf8_lossy(&out1.stderr)
    );
    let parsed = JsonValue::parse(&String::from_utf8_lossy(&out1.stdout)).expect("json receipt");
    assert!(
        parsed.get("git_tree").and_then(JsonValue::as_str).is_some(),
        "expected git_tree provenance in receipt: {parsed:?}"
    );

    // 2. `bilanx ready` exercises `AdapterProbe::probe_git` under lowercase `git_config_count` + poisoned `PATH`.
    let out2 = Command::new(BILANX)
        .args([
            "ready",
            "--json",
            "--project-root",
            &repo_s,
            "--store-dir",
            &store_s,
        ])
        .env("PATH", &poisoned_path)
        .env("git_config_count", "1")
        .env("git_config_key_0", "core.fsmonitor")
        .env("git_config_value_0", &env_payload)
        .stdin(Stdio::null())
        .output()
        .expect("run bilanx ready");
    assert!(
        out2.status.success(),
        "bilanx ready failed: {}",
        String::from_utf8_lossy(&out2.stderr)
    );

    assert!(!canary_env.exists(), "GIT_CONFIG_COUNT fsmonitor executed!");
    assert!(
        !canary_global.exists(),
        "GIT_CONFIG_GLOBAL fsmonitor executed!"
    );
    assert!(
        !canary_local.exists(),
        "repo-local core.fsmonitor executed!"
    );
    assert!(!canary_path.exists(), "PATH spoofed git.cmd executed!");
}
