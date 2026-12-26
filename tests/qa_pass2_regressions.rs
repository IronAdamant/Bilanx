//! Pass #2 Adversarial QA regression tests (`B-P2-1`..`B-P2-4`).
//!
//! Covers symlink/Windows reparse-point rejection across corpus, seeds, promote,
//! and MCP `corpus_dir` confinement (`B-P2-1`); `promote --dest` guards against
//! `.git`/`.sigillum`, ADS, and Windows DOS devices (`B-P2-2`); `store_dir` guards
//! and mutating MCP `store_dir` refusal (`B-P2-3`); and 60 s git provenance timeout
//! plus fail-closed behavior when `git_tree` fails inside a git repo (`B-P2-4`).
//! (`B-P2-5` strict `bilanx-mcp` CLI flag checks live in `tests/conventions_and_mcp.rs`.)

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::process::Stdio;
use std::process::Command;
use std::time::Duration;

use bilanx::adapters::cargo_fuzz::{CargoFuzzAdapter, CargoFuzzConfig};
use bilanx::adapters::proptest::{ProptestAdapter, ProptestConfig};
use bilanx::cli::{CliOutput, CliRunner};
use bilanx::corpus::RegressionCorpus;
use bilanx::mcp::BilanxMcpHandler;
use bilanx::receipt::{DivergenceReceipt, ReceiptStatus, DEFAULT_GIT_PROVENANCE_TIMEOUT_MS};
use bilanx::velum::crypto::id_hex;
use bilanx::velum::json::JsonValue;
use bilanx::velum::mcp::{handle_jsonrpc_line, Access};
use bilanx::velum::os_tools::{probe_binary, ToolLedgerState};

const _: () = assert!(DEFAULT_GIT_PROVENANCE_TIMEOUT_MS >= 60_000);

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let dir = env::temp_dir().join(format!("bilanx-qa2-{prefix}-{}", id_hex(6)));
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

fn jstr(s: &str) -> JsonValue {
    JsonValue::Str(s.to_string())
}

fn jcmd(s: &str) -> JsonValue {
    JsonValue::Array(vec![jstr(s)])
}

fn pstr(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn run_cli(xs: &[&str]) -> CliOutput {
    CliRunner.run_args(&xs.iter().map(|s| (*s).to_string()).collect::<Vec<_>>())
}

fn cli_dual(
    sub: &str,
    root: &str,
    store: &str,
    rcmd: &str,
    tcmd: &str,
    extra: &[&str],
) -> CliOutput {
    let (rq, tq) = (format!("\"{rcmd}\""), format!("\"{tcmd}\""));
    let mut args = vec![sub, "--json", "--project-root", root, "--store-dir", store];
    args.extend_from_slice(&["--ref-cmd", &rq, "--target-cmd", &tq]);
    args.extend_from_slice(extra);
    run_cli(&args)
}

fn compile_helper_bin(dir: &Path, name: &str, src: &str) -> PathBuf {
    let rs = dir.join(format!("{name}.rs"));
    fs::write(&rs, src).unwrap();
    let ext = if cfg!(windows) { ".exe" } else { "" };
    let bin = dir.join(format!("{name}{ext}"));
    let mut cmd = Command::new("rustc");
    cmd.args(["--edition=2021", "-C", "debuginfo=0"]);
    if cfg!(all(windows, target_env = "gnu")) {
        cmd.args(["-C", "link-self-contained=yes"]);
    }
    assert!(cmd.arg("-o").arg(&bin).arg(&rs).status().unwrap().success());
    bin
}

fn create_dir_link(target: &Path, link: &Path) -> bool {
    #[cfg(windows)]
    {
        let st = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([link, target])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        st.is_ok_and(|s| s.success())
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
}

fn create_file_symlink(target: &Path, link: &Path) -> bool {
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(target, link).is_ok()
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
}

fn mcp_call(handler: &BilanxMcpHandler, tool: &str, args: Vec<(&str, JsonValue)>) -> JsonValue {
    let params = JsonValue::object(vec![
        ("name", jstr(tool)),
        ("arguments", JsonValue::object(args)),
    ]);
    let req = JsonValue::object(vec![
        ("jsonrpc", jstr("2.0")),
        ("id", JsonValue::Int(1)),
        ("method", jstr("tools/call")),
        ("params", params),
    ])
    .to_json_string();
    JsonValue::parse(&handle_jsonrpc_line(handler, Access::ReadWrite, &req).unwrap()).unwrap()
}

fn assert_denied(handler: &BilanxMcpHandler, tool: &str, args: Vec<(&str, JsonValue)>, ctx: &str) {
    let resp = mcp_call(handler, tool, args);
    let is_err = resp
        .get("result")
        .and_then(|r| r.get("isError"))
        .and_then(JsonValue::as_bool);
    let raw = resp.to_json_string();
    assert!(
        is_err == Some(true) && raw.contains("policy_denied"),
        "{ctx}: {raw}"
    );
}

const ECHO_SRC: &str = "use std::io::{self,Read,Write}; fn main(){let mut b=Vec::new(); io::stdin().read_to_end(&mut b).unwrap(); io::stdout().write_all(&b).unwrap();}";
const DIV_SRC: &str = "use std::io::{self,Read,Write}; fn main(){let mut b=Vec::new(); io::stdin().read_to_end(&mut b).unwrap(); if !b.is_empty(){std::process::exit(1);} io::stdout().write_all(&b).unwrap();}";

#[test]
fn b_p2_1_rejects_symlinks_junctions_and_unconfined_mcp_corpus_dir() {
    let tmp = TempDir::new("bp2-1");
    let (repo, store, outside) = (
        tmp.path().join("repo"),
        tmp.path().join("store"),
        tmp.path().join("outside"),
    );
    let out_seeds = outside.join("seeds");
    for d in [&repo, &out_seeds, &store.join("reproducers")] {
        fs::create_dir_all(d).unwrap();
    }
    let secret = outside.join("OUTSIDE_SECRET.txt");
    fs::write(&secret, b"TOP_SECRET_CREDENTIAL_XYZ123").unwrap();
    fs::write(out_seeds.join("01.bin"), b"SECRET_TOKEN_FROM_HOST").unwrap();

    let echo_s = pstr(&compile_helper_bin(tmp.path(), "echo_ok", ECHO_SRC));
    let fail_s = pstr(&compile_helper_bin(tmp.path(), "fail_div", DIV_SRC));
    let (repo_s, store_s) = (pstr(&repo), pstr(&store));

    // 1. File symlinks in reproducers/ and seed_dir (when OS allows file symlinks).
    if create_file_symlink(&secret, &store.join("reproducers/div-999.bin")) {
        let corpus = RegressionCorpus::new(store.clone());
        assert!(corpus.load_reproducers().is_err());
        assert!(corpus
            .promote("div-999", &repo, Path::new("tests/stolen"))
            .is_err());
        assert!(!repo.join("tests/stolen/div-999.bin").exists());
        assert_eq!(
            cli_dual("replay", &repo_s, &store_s, &echo_s, &echo_s, &[]).exit_code,
            1
        );
    }
    let seed_sym = repo.join("seeds_sym");
    fs::create_dir_all(&seed_sym).unwrap();
    if create_file_symlink(&secret, &seed_sym.join("01.bin")) {
        assert!(RegressionCorpus::load_seed_dir(&seed_sym).is_err());
        let s_store = tmp.path().join("seed-store");
        let extra = [
            "--generator",
            "corpus",
            "--corpus-dir",
            &pstr(&seed_sym),
            "--cases",
            "1",
        ];
        assert_eq!(
            cli_dual("run", &repo_s, &pstr(&s_store), &echo_s, &fail_s, &extra).exit_code,
            1
        );
        assert!(!s_store.join("reproducers").exists());
    }

    // 2. Directory junctions/symlinks on ancestor dir and reproducers dir.
    let junc_parent = tmp.path().join("junc_parent");
    assert!(create_dir_link(&outside, &junc_parent));
    assert!(RegressionCorpus::load_seed_dir(&junc_parent.join("seeds")).is_err());
    let junc_store = tmp.path().join("junc_store_root");
    fs::create_dir_all(&junc_store).unwrap();
    assert!(create_dir_link(&out_seeds, &junc_store.join("reproducers")));
    let junc_corpus = RegressionCorpus::new(junc_store);
    assert!(junc_corpus.load_reproducers().is_err());
    assert!(junc_corpus
        .promote("01", &repo, Path::new("tests/stolen"))
        .is_err());

    // 3. MCP bilanx_run strictly confines corpus_dir inside project_root.
    let handler = BilanxMcpHandler::new();
    assert!(create_dir_link(&out_seeds, &repo.join("junc_seeds")));
    for d in [repo.join(".git"), repo.join(".sigillum")] {
        fs::create_dir_all(d).unwrap();
    }
    let out_s = pstr(&out_seeds);
    for bad in [
        out_s.as_str(),
        "../outside/seeds",
        "junc_seeds",
        ".git",
        ".sigillum",
        "CONIN$",
        "seeds:ads",
    ] {
        assert_denied(
            &handler,
            "bilanx_run",
            vec![
                ("project_root", jstr(&repo_s)),
                ("ref_cmd", jcmd(&echo_s)),
                ("target_cmd", jcmd(&fail_s)),
                ("generator", jstr("corpus")),
                ("corpus_dir", jstr(bad)),
                ("cases", JsonValue::Int(1)),
            ],
            bad,
        );
    }
    assert!(!repo.join(".bilanx/reproducers").exists());

    // Positive control: real in-repo corpus_dir succeeds via MCP.
    let clean = tmp.path().join("clean_repo");
    fs::create_dir_all(clean.join("seeds")).unwrap();
    fs::write(clean.join("seeds/01.bin"), b"safe-seed").unwrap();
    let ok = mcp_call(
        &handler,
        "bilanx_run",
        vec![
            ("project_root", jstr(&pstr(&clean))),
            ("ref_cmd", jcmd(&echo_s)),
            ("target_cmd", jcmd(&echo_s)),
            ("generator", jstr("corpus")),
            ("corpus_dir", jstr("seeds")),
            ("cases", JsonValue::Int(1)),
        ],
    );
    assert!(ok.to_json_string().contains("\\\"status\\\":\\\"pass\\\""));
}

#[test]
fn b_p2_2_promote_rejects_git_sigillum_ntfs_aliases_ads_and_dos_devices() {
    let tmp = TempDir::new("bp2-2");
    let (repo, store) = (tmp.path().join("repo"), tmp.path().join("store"));
    fs::create_dir_all(repo.join(".git/hooks")).unwrap();
    fs::create_dir_all(repo.join(".sigillum")).unwrap();
    let rec = RegressionCorpus::new(store.clone())
        .save_reproducer(b"X", 1, 1, 0, 1, "div")
        .unwrap();
    let (repo_s, store_s) = (pstr(&repo), pstr(&store));

    const BAD: &str = ".sigillum|.SIGILLUM|.sigillum.|.sigillum.. |.sigillum/sub|\
        .git|.GIT|.git.|.git.. |.git/hooks|nested/.git/hooks|\
        CON|CONIN$|CONOUT$|CLOCK$|PRN|AUX|NUL|COM1|com9.txt|LPT1|LPT9 . |\
        tests/CONIN$|tests:stream|tests/corpus:ads|\\\\.\\CON|\\\\?\\CON";
    for bad in BAD.split('|') {
        let out = run_cli(&[
            "promote",
            "--id",
            &rec.id,
            "--dest",
            bad,
            "--project-root",
            &repo_s,
            "--store-dir",
            &store_s,
            "--json",
        ]);
        assert_eq!(out.exit_code, 1, "promote --dest '{bad}' must fail");
    }
    assert!(!repo.join(".sigillum/div-001.bin").exists());
    assert!(!repo.join(".git/div-001.bin").exists());
    assert!(!repo.join(".git/hooks/div-001.bin").exists());

    let ok = run_cli(&[
        "promote",
        "--id",
        &rec.id,
        "--dest",
        "tests/corpus",
        "--project-root",
        &repo_s,
        "--store-dir",
        &store_s,
        "--json",
    ]);
    assert_eq!(ok.exit_code, 0, "stderr={}", ok.stderr);
    assert_eq!(
        fs::read(repo.join("tests/corpus/div-001.bin")).unwrap(),
        b"X"
    );
}

#[test]
fn b_p2_3_store_dir_guards_and_mutating_mcp_reject_caller_store_dir() {
    let tmp = TempDir::new("bp2-3");
    let (repo, outside) = (tmp.path().join("repo"), tmp.path().join("outside"));
    for d in [repo.join(".sigillum"), repo.join(".git"), outside.clone()] {
        fs::create_dir_all(d).unwrap();
    }
    let junc = repo.join("junc_store");
    assert!(create_dir_link(&outside, &junc));

    let echo_s = pstr(&compile_helper_bin(tmp.path(), "echo_b3", ECHO_SRC));
    let repo_s = pstr(&repo);
    let bad_stores = [
        pstr(&repo.join(".sigillum")),
        format!("{}\\.sigillum. ", repo.display()),
        pstr(&repo.join(".git")),
        format!("{}\\.git.", repo.display()),
        pstr(&repo.join(".git/objects")),
        "CONIN$".into(),
        "NUL".into(),
        format!("{}\\store:ads", repo.display()),
        pstr(&junc),
        pstr(&junc.join("sub")),
    ];
    for bad in &bad_stores {
        assert_eq!(
            run_cli(&[
                "ready",
                "--json",
                "--project-root",
                &repo_s,
                "--store-dir",
                bad
            ])
            .exit_code,
            1,
            "{bad}"
        );
        assert_eq!(
            cli_dual("run", &repo_s, bad, &echo_s, &echo_s, &["--cases", "1"]).exit_code,
            1,
            "{bad}"
        );
    }

    let handler = BilanxMcpHandler::new();
    for s in [
        pstr(&repo.join(".sigillum")),
        pstr(&repo.join(".git")),
        pstr(&outside.join("ext")),
        "CONIN$".into(),
    ] {
        let run_args = vec![
            ("project_root", jstr(&repo_s)),
            ("store_dir", jstr(&s)),
            ("ref_cmd", jcmd(&echo_s)),
            ("target_cmd", jcmd(&echo_s)),
            ("cases", JsonValue::Int(1)),
        ];
        assert_denied(&handler, "bilanx_run", run_args, &s);
        let fuzz_args = vec![
            ("project_root", jstr(&repo_s)),
            ("store_dir", jstr(&s)),
            ("target", jstr("decode")),
        ];
        assert_denied(&handler, "bilanx_fuzz", fuzz_args, &s);
    }

    for bad in [
        pstr(&repo.join(".sigillum")),
        pstr(&repo.join(".git")),
        "CONIN$".into(),
        pstr(&junc),
    ] {
        assert_denied(
            &handler,
            "bilanx_ready",
            vec![("project_root", jstr(&repo_s)), ("store_dir", jstr(&bad))],
            &bad,
        );
        let rep_args = vec![
            ("project_root", jstr(&repo_s)),
            ("store_dir", jstr(&bad)),
            ("ref_cmd", jcmd(&echo_s)),
            ("target_cmd", jcmd(&echo_s)),
        ];
        assert_denied(&handler, "bilanx_replay", rep_args, &bad);
    }
    assert!(!repo.join(".sigillum/receipts").exists());
    assert!(!repo.join(".git/receipts").exists());
}

#[test]
fn b_p2_4_git_provenance_scales_timeout_and_fails_closed_when_git_tree_fails() {
    if probe_binary("git") != ToolLedgerState::Pass {
        return;
    }
    let tmp = TempDir::new("bp2-4");
    let echo_s = pstr(&compile_helper_bin(tmp.path(), "echo_b4", ECHO_SRC));

    // 1. Healthy git repo succeeds; zero timeout fails provenance cleanly.
    let good = tmp.path().join("good_repo");
    fs::create_dir_all(&good).unwrap();
    for args in [
        &["init", "-q"][..],
        &["config", "user.name", "T"][..],
        &["config", "user.email", "t@e.invalid"][..],
    ] {
        assert!(Command::new("git")
            .arg("-C")
            .arg(&good)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    fs::write(good.join("a.txt"), "ok\n").unwrap();
    let (_, t0, l0) = DivergenceReceipt::stamp_git_provenance_with_timeout(&good, Duration::ZERO);
    assert!(
        t0.is_none()
            && l0.status == ToolLedgerState::Fail
            && DivergenceReceipt::provenance_failed(&t0, &l0)
    );

    let good_out = cli_dual(
        "run",
        &pstr(&good),
        &pstr(&tmp.path().join("good-store")),
        &echo_s,
        &echo_s,
        &["--cases", "1"],
    );
    assert_eq!(good_out.exit_code, 0, "out={}", good_out.stdout);
    assert!(JsonValue::parse(&good_out.stdout)
        .unwrap()
        .get("git_tree")
        .and_then(JsonValue::as_str)
        .is_some());

    // 2. Broken git repo fails closed across run, replay, proptest, and cargo-fuzz.
    let (broken, bstore) = (
        tmp.path().join("broken_repo"),
        tmp.path().join("broken_store"),
    );
    fs::create_dir_all(&broken).unwrap();
    fs::write(broken.join(".git"), "gitdir: ./missing_gitdir\n").unwrap();
    fs::write(
        broken.join("Cargo.toml"),
        "[package]\nname=\"x\"\nversion=\"0.1.0\"\n",
    )
    .unwrap();
    let (brok_s, bst_s) = (pstr(&broken), pstr(&bstore));

    let r_run = cli_dual("run", &brok_s, &bst_s, &echo_s, &echo_s, &["--cases", "2"]);
    assert_eq!(r_run.exit_code, 1);
    let j_run = JsonValue::parse(&r_run.stdout).unwrap();
    assert_eq!(
        j_run.get("status").and_then(JsonValue::as_str),
        Some("fail")
    );
    assert_eq!(j_run.get("git_tree"), Some(&JsonValue::Null));

    let corpus = RegressionCorpus::new(bstore);
    corpus.save_reproducer(b"ok", 2, 0, 0, 0, "seed").unwrap();
    assert_eq!(
        cli_dual("replay", &brok_s, &bst_s, &echo_s, &echo_s, &[]).exit_code,
        1
    );

    let mock_pt = compile_helper_bin(
        tmp.path(),
        "mock_pt_ok",
        r#"fn main() { println!("test result: ok. 2 passed; 0 failed; 0 ignored;"); }"#,
    );
    let pt = ProptestAdapter.run(
        &ProptestConfig {
            project_root: broken.clone(),
            seed: 1,
            filter: None,
            timeout_secs: 10,
            cargo_bin: Some(pstr(&mock_pt)),
        },
        &corpus,
    );
    assert!(pt.status == ReceiptStatus::Fail && !pt.is_pass());

    let mock_fz = compile_helper_bin(
        tmp.path(),
        "mock_fz_ok",
        r#"use std::env; fn main() { let a: Vec<String> = env::args().collect(); if a.get(2).map(String::as_str) == Some("--version") { println!("cargo-fuzz 0.13"); return; } eprintln!("Done 100 runs in 1 second(s)"); }"#,
    );
    let fz = CargoFuzzAdapter.run(
        &CargoFuzzConfig {
            project_root: broken,
            target: "fuzz_t".into(),
            max_seconds: 5,
            max_runs: 100,
            cargo_bin: Some(pstr(&mock_fz)),
        },
        &corpus,
    );
    assert!(fz.status == ReceiptStatus::Fail && !fz.is_pass());

    // 3. Non-git temp dir still passes (git ledger = NOT_RUN).
    let plain = tmp.path().join("plain_dir");
    fs::create_dir_all(&plain).unwrap();
    assert_eq!(
        cli_dual(
            "run",
            &pstr(&plain),
            &pstr(&tmp.path().join("plain-store")),
            &echo_s,
            &echo_s,
            &["--cases", "1"]
        )
        .exit_code,
        0
    );
}
