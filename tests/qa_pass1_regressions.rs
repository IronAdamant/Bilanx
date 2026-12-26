//! Pass #1 Adversarial QA regression tests (`B1`, `B2`, `B4`, `B5`).
//!
//! Verifies zero `.git/objects/` mutations on read-only `bilanx_replay` &
//! provenance stamping, checked/clamped `u64::MAX` timeouts, campaign deadline
//! enforcement during shrinking, and 6-way concurrent corpus persistence.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use bilanx::cli::CliRunner;
use bilanx::corpus::RegressionCorpus;
use bilanx::dual_runner::{DualBinaryRunner, DualRunConfig};
use bilanx::mcp::BilanxMcpHandler;
use bilanx::mutator::GeneratorMode;
use bilanx::receipt::{DivergenceReceipt, ReceiptStatus};
use bilanx::velum::crypto::{id_hex, sha256_hex};
use bilanx::velum::json::JsonValue;
use bilanx::velum::mcp::{handle_jsonrpc_line, Access};
use bilanx::velum::os_tools::{probe_binary, ToolLedgerState};

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let dir = env::temp_dir().join(format!("bilanx-qa1-{prefix}-{}", id_hex(6)));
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

fn compile_helper_bin(dir: &Path, name: &str, src: &str) -> PathBuf {
    let rs_path = dir.join(format!("{name}.rs"));
    fs::write(&rs_path, src).expect("write helper source");
    let exe_name = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    let bin_path = dir.join(exe_name);
    let mut cmd = Command::new("rustc");
    cmd.args(["--edition=2021", "-C", "debuginfo=0"]);
    if cfg!(all(windows, target_env = "gnu")) {
        cmd.args(["-C", "link-self-contained=yes"]);
    }
    let st = cmd.arg("-o").arg(&bin_path).arg(&rs_path).status().unwrap();
    assert!(st.success(), "rustc failed compiling {name}");
    bin_path
}

fn snapshot_tree_hashes(root: &Path) -> Vec<(String, String)> {
    let mut stack = vec![root.to_path_buf()];
    let mut out = Vec::new();
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.is_file() {
                let rel = p
                    .strip_prefix(root)
                    .unwrap_or(&p)
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((rel, sha256_hex(&fs::read(&p).unwrap_or_default())));
            }
        }
    }
    out.sort();
    out
}

const REF_ECHO_SRC: &str = r#"
use std::io::{self, Read, Write};
fn main() {
    let mut buf = Vec::new();
    io::stdin().read_to_end(&mut buf).unwrap();
    io::stdout().write_all(&buf).unwrap();
}
"#;

const BUGGY_0X42_SRC: &str = r#"
use std::io::{self, Read, Write};
fn main() {
    let mut buf = Vec::new();
    io::stdin().read_to_end(&mut buf).unwrap();
    if buf.contains(&0x42) {
        eprintln!("underflow panic on magic byte 0x42");
        std::process::exit(1);
    }
    io::stdout().write_all(&buf).unwrap();
}
"#;

#[test]
fn b1_replay_and_provenance_make_zero_git_object_writes_and_never_leak_bilanx() {
    if probe_binary("git") != ToolLedgerState::Pass {
        return;
    }
    let tmp = TempDir::new("b1-git-objects");
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();

    let run_git = |args: &[&str]| {
        let st = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .status()
            .expect("spawn git");
        assert!(st.success(), "git {args:?} failed");
    };
    run_git(&["init", "-q"]);
    run_git(&["config", "user.name", "Bilanx Test"]);
    run_git(&["config", "user.email", "bilanx@example.invalid"]);
    fs::write(repo.join("tracked.txt"), "seed\n").unwrap();
    run_git(&["add", "tracked.txt"]);
    run_git(&[
        "-c",
        "gc.auto=0",
        "-c",
        "maintenance.auto=false",
        "commit",
        "-q",
        "-m",
        "init",
    ]);

    let store = repo.join(".bilanx");
    let corpus = RegressionCorpus::new(store.clone());
    corpus
        .save_reproducer(b"ok", 2, 0, 0, 0, "b1-repro")
        .unwrap();
    fs::create_dir_all(store.join("receipts")).unwrap();
    fs::write(
        store.join("receipts").join("latest.json"),
        "{\"bilanx_secret_blob\":\"must-never-enter-git-objects\"}\n",
    )
    .unwrap();
    fs::write(repo.join("untracked_dirty.txt"), "dirty working tree\n").unwrap();

    let objects_dir = repo.join(".git").join("objects");
    let index_path = repo.join(".git").join("index");
    let objects_before = snapshot_tree_hashes(&objects_dir);
    let index_before = sha256_hex(&fs::read(&index_path).unwrap());

    let (_, tree1, ledger1) = DivergenceReceipt::stamp_git_provenance(&repo);
    assert_eq!(ledger1.status, ToolLedgerState::Pass);
    assert!(tree1.is_some());
    assert_eq!(snapshot_tree_hashes(&objects_dir), objects_before);
    assert_eq!(sha256_hex(&fs::read(&index_path).unwrap()), index_before);

    let echo_bin = compile_helper_bin(tmp.path(), "ok_echo", "fn main() { print!(\"ok\"); }\n");
    let handler = BilanxMcpHandler::new();
    let req = JsonValue::object(vec![
        ("jsonrpc", JsonValue::Str("2.0".into())),
        ("id", JsonValue::Int(99)),
        ("method", JsonValue::Str("tools/call".into())),
        (
            "params",
            JsonValue::object(vec![
                ("name", JsonValue::Str("bilanx_replay".into())),
                (
                    "arguments",
                    JsonValue::object(vec![
                        (
                            "ref_cmd",
                            JsonValue::Array(vec![JsonValue::Str(
                                echo_bin.to_string_lossy().into_owned(),
                            )]),
                        ),
                        (
                            "target_cmd",
                            JsonValue::Array(vec![JsonValue::Str(
                                echo_bin.to_string_lossy().into_owned(),
                            )]),
                        ),
                        (
                            "project_root",
                            JsonValue::Str(repo.to_string_lossy().into_owned()),
                        ),
                    ]),
                ),
            ]),
        ),
    ])
    .to_json_string();
    let resp = handle_jsonrpc_line(&handler, Access::ReadOnly, &req).unwrap();
    assert!(resp.contains("\\\"status\\\":\\\"pass\\\""), "resp={resp}");
    assert_eq!(snapshot_tree_hashes(&objects_dir), objects_before);
    assert_eq!(sha256_hex(&fs::read(&index_path).unwrap()), index_before);
}

#[test]
fn b2_extreme_timeout_flags_u64_max_never_panic() {
    let tmp = TempDir::new("b2-u64max");
    let project = tmp.path().join("repo");
    let store = tmp.path().join("store");
    fs::create_dir_all(&project).unwrap();
    let echo_bin = compile_helper_bin(tmp.path(), "echo_ok", REF_ECHO_SRC);
    let bin_s = echo_bin.to_string_lossy().into_owned();

    let cli = CliRunner;
    let out = cli.run_args(&[
        "run".into(),
        "--json".into(),
        "--project-root".into(),
        project.to_string_lossy().into_owned(),
        "--store-dir".into(),
        store.to_string_lossy().into_owned(),
        "--ref-cmd".into(),
        format!("\"{bin_s}\""),
        "--target-cmd".into(),
        format!("\"{bin_s}\""),
        "--cases".into(),
        "1".into(),
        "--max-seconds".into(),
        u64::MAX.to_string(),
        "--case-timeout-ms".into(),
        u64::MAX.to_string(),
        "--shrink-timeout-ms".into(),
        u64::MAX.to_string(),
    ]);
    assert_eq!(out.exit_code, 0, "out={} err={}", out.stdout, out.stderr);

    let corpus = RegressionCorpus::new(store.clone());
    corpus.save_reproducer(b"ok", 2, 0, 0, 0, "seed").unwrap();
    let replay_out = cli.run_args(&[
        "replay".into(),
        "--json".into(),
        "--project-root".into(),
        project.to_string_lossy().into_owned(),
        "--store-dir".into(),
        store.to_string_lossy().into_owned(),
        "--ref-cmd".into(),
        format!("\"{bin_s}\""),
        "--target-cmd".into(),
        format!("\"{bin_s}\""),
        "--wait-ms".into(),
        u64::MAX.to_string(),
        "--case-timeout-ms".into(),
        u64::MAX.to_string(),
    ]);
    assert_eq!(
        replay_out.exit_code, 0,
        "out={} err={}",
        replay_out.stdout, replay_out.stderr
    );
}

#[test]
fn b4_run_max_seconds_is_enforced_during_shrinking() {
    let tmp = TempDir::new("b4-shrink-deadline");
    let project = tmp.path().join("repo");
    let store = tmp.path().join("store");
    let seeds = tmp.path().join("seeds");
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(&seeds).unwrap();
    fs::write(seeds.join("s1.bin"), vec![b'B'; 64]).unwrap();

    let slow_ref = compile_helper_bin(
        tmp.path(),
        "slow_ref",
        "use std::{thread, time::Duration}; fn main() { thread::sleep(Duration::from_millis(120)); print!(\"ref\"); }\n",
    );
    let slow_tgt = compile_helper_bin(
        tmp.path(),
        "slow_tgt",
        r#"
        use std::io::{self, Read};
        use std::thread;
        use std::time::Duration;
        fn main() {
            let mut buf = Vec::new();
            let _ = io::stdin().read_to_end(&mut buf);
            thread::sleep(Duration::from_millis(120));
            if !buf.is_empty() { std::process::exit(1); }
            print!("ref");
        }
        "#,
    );
    let _ = Command::new(&slow_ref).stdin(Stdio::null()).output();
    let _ = Command::new(&slow_tgt).stdin(Stdio::null()).output();

    let runner = DualBinaryRunner::new(project, RegressionCorpus::new(store));
    let mut cfg = DualRunConfig::new(
        vec![slow_ref.to_string_lossy().into_owned()],
        vec![slow_tgt.to_string_lossy().into_owned()],
    );
    cfg.cases = 5;
    cfg.generator = GeneratorMode::Corpus;
    cfg.corpus_dir = Some(seeds);
    cfg.max_seconds = Some(1);
    cfg.shrink_timeout_ms = 8_000;
    cfg.max_shrink_steps = 256;

    let started = std::time::Instant::now();
    let receipt = runner.run(&cfg);
    let elapsed_ms = started.elapsed().as_millis();
    assert_eq!(receipt.status, ReceiptStatus::Fail, "receipt={receipt:?}");
    assert_eq!(receipt.divergences_found, 1, "receipt={receipt:?}");
    assert_eq!(receipt.reproducers.len(), 1, "receipt={receipt:?}");
    assert!(
        elapsed_ms < 2_200,
        "max_seconds=1 & shrink_timeout_ms=8000 took {elapsed_ms}ms"
    );
}

#[test]
fn b5_six_way_concurrent_runs_preserve_all_reproducers_and_index_entries() {
    let tmp = TempDir::new("b5-concurrent");
    let project = tmp.path().join("repo");
    let store = tmp.path().join("store");
    fs::create_dir_all(&project).unwrap();

    let ref_bin = compile_helper_bin(tmp.path(), "c_ref", REF_ECHO_SRC);
    let buggy_bin = compile_helper_bin(tmp.path(), "c_buggy", BUGGY_0X42_SRC);
    let bilanx_bin = env!("CARGO_BIN_EXE_bilanx");

    let mut children = Vec::new();
    let mut expected_hashes = Vec::new();
    for idx in 1..=6usize {
        let seed_dir = tmp.path().join(format!("seed-{idx}"));
        fs::create_dir_all(&seed_dir).unwrap();
        let payload = vec![0x42u8; idx];
        expected_hashes.push(format!("sha256:{}", sha256_hex(&payload)));
        fs::write(seed_dir.join("p.bin"), &payload).unwrap();

        let child = Command::new(bilanx_bin)
            .args([
                "run",
                "--json",
                "--project-root",
                &project.to_string_lossy(),
                "--store-dir",
                &store.to_string_lossy(),
                "--ref-cmd",
                &format!("\"{}\"", ref_bin.to_string_lossy()),
                "--target-cmd",
                &format!("\"{}\"", buggy_bin.to_string_lossy()),
                "--generator",
                "corpus",
                "--corpus-dir",
                &seed_dir.to_string_lossy(),
                "--cases",
                "1",
                "--max-shrink-steps",
                "0",
            ])
            .spawn()
            .expect("spawn concurrent bilanx");
        children.push(child);
    }

    for child in children {
        let out = child.wait_with_output().expect("wait child");
        assert_eq!(out.status.code(), Some(1));
    }

    let rep_dir = store.join("reproducers");
    let bin_count = fs::read_dir(&rep_dir)
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("bin"))
        .count();
    assert_eq!(bin_count, 6);

    let index_raw = fs::read_to_string(rep_dir.join("index.json")).expect("read index.json");
    let index_val = JsonValue::parse(&index_raw).expect("valid index.json");
    let entries = index_val
        .get("reproducers")
        .and_then(JsonValue::as_array)
        .expect("reproducers array");
    assert_eq!(entries.len(), 6);
    let actual_hashes: Vec<String> = entries
        .iter()
        .filter_map(|e| {
            e.get("input_sha256")
                .and_then(JsonValue::as_str)
                .map(str::to_string)
        })
        .collect();
    for h in expected_hashes {
        assert!(actual_hashes.contains(&h), "missing {h}");
    }
}
