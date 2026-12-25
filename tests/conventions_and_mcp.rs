//! Tests for the 4 Shared Standalone Conventions (`$HOME`/root refusal, compact
//! `<= 2048` byte default + `verbose: true`, 5-state `HealthState` distinct from
//! 5-state `ToolLedgerState`, bounded `wait_ms`), zero `.git/index` mutation during
//! working-tree provenance stamping, and MCP JSON-RPC 2.0 dispatch (`bilanx-mcp`).

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use bilanx::adapters::LedgerItem;
use bilanx::cli::CliRunner;
use bilanx::corpus::{RegressionCorpus, ReproducerRecord};
use bilanx::mcp::BilanxMcpHandler;
use bilanx::receipt::{DivergenceReceipt, ReceiptStatus, RunMode};
use bilanx::velum::compact::DEFAULT_MAX_BYTES;
use bilanx::velum::crypto::{id_hex, sha256_hex};
use bilanx::velum::json::JsonValue;
use bilanx::velum::mcp::{handle_jsonrpc_line, Access};
use bilanx::velum::os_tools::{probe_binary, ToolLedgerState};

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let dir = env::temp_dir().join(format!("bilanx-conv-{prefix}-{}", id_hex(6)));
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

#[test]
fn home_and_filesystem_root_are_hard_refused_unless_allow_home_root_is_set() {
    let cli = CliRunner;
    let home = env::var("USERPROFILE")
        .or_else(|_| env::var("HOME"))
        .unwrap_or_else(|_| {
            if cfg!(windows) {
                r"C:\Users\alice".to_string()
            } else {
                "/home/alice".to_string()
            }
        });
    let fs_root = if cfg!(windows) { r"C:\" } else { "/" };

    // CLI refuses $HOME and filesystem root by default.
    let home_out = cli.run_args(&[
        "ready".into(),
        "--json".into(),
        "--project-root".into(),
        home.clone(),
    ]);
    assert_eq!(home_out.exit_code, 1, "must refuse $HOME");
    assert!(
        home_out.stderr.contains("refusing home directory"),
        "stderr={}",
        home_out.stderr
    );

    let root_out = cli.run_args(&[
        "ready".into(),
        "--json".into(),
        "--project-root".into(),
        fs_root.to_string(),
    ]);
    assert_eq!(root_out.exit_code, 1, "must refuse filesystem root");
    assert!(
        root_out.stderr.contains("refusing filesystem root"),
        "stderr={}",
        root_out.stderr
    );

    // MCP also refuses $HOME unless allow_home_root: true.
    let handler = BilanxMcpHandler::new();
    let req = JsonValue::object(vec![
        ("jsonrpc", JsonValue::Str("2.0".into())),
        ("id", JsonValue::Int(1)),
        ("method", JsonValue::Str("tools/call".into())),
        (
            "params",
            JsonValue::object(vec![
                ("name", JsonValue::Str("bilanx_ready".into())),
                (
                    "arguments",
                    JsonValue::object(vec![("project_root", JsonValue::Str(home.clone()))]),
                ),
            ]),
        ),
    ])
    .to_json_string();
    let resp = handle_jsonrpc_line(&handler, Access::ReadWrite, &req).unwrap();
    let parsed = JsonValue::parse(&resp).unwrap();
    assert_eq!(
        parsed
            .get("result")
            .and_then(|r| r.get("isError"))
            .and_then(JsonValue::as_bool),
        Some(true)
    );
    assert!(resp.contains("policy_denied"), "resp={resp}");
}

#[test]
fn ready_health_states_are_honest_read_only_and_distinct_from_tool_ledger() {
    let tmp = TempDir::new("health");
    let project = tmp.path().join("repo");
    let store = tmp.path().join("ext-store");
    fs::create_dir_all(&project).unwrap();

    let cli = CliRunner;
    // 1. Fresh empty store -> READY_EMPTY and does NOT create store dir on disk!
    let out_empty = cli.run_args(&[
        "ready".into(),
        "--json".into(),
        "--project-root".into(),
        project.to_string_lossy().into_owned(),
        "--store-dir".into(),
        store.to_string_lossy().into_owned(),
    ]);
    assert_eq!(out_empty.exit_code, 0, "stderr={}", out_empty.stderr);
    assert!(
        !store.exists(),
        "bilanx ready must not mutate disk when probing"
    );
    let j1 = JsonValue::parse(&out_empty.stdout).expect("valid ready json");
    assert_eq!(j1.get("ready").and_then(JsonValue::as_bool), Some(true));
    assert_eq!(
        j1.get("health").and_then(JsonValue::as_str),
        Some("READY_EMPTY")
    );
    assert_eq!(
        j1.get("reproducer_count").and_then(JsonValue::as_u64),
        Some(0)
    );
    assert!(out_empty.stdout.len() <= DEFAULT_MAX_BYTES);

    // 2. Populated corpus -> READY (reproducer_count == 1).
    let corpus = RegressionCorpus::new(store.clone());
    corpus
        .save_reproducer(b"abc", 10, 3, 0, 1, "mismatch")
        .unwrap();
    let out_pop = cli.run_args(&[
        "ready".into(),
        "--json".into(),
        "--project-root".into(),
        project.to_string_lossy().into_owned(),
        "--store-dir".into(),
        store.to_string_lossy().into_owned(),
    ]);
    assert_eq!(out_pop.exit_code, 0);
    let j2 = JsonValue::parse(&out_pop.stdout).unwrap();
    assert_eq!(j2.get("health").and_then(JsonValue::as_str), Some("READY"));
    assert_eq!(
        j2.get("reproducer_count").and_then(JsonValue::as_u64),
        Some(1)
    );

    // 3. Corrupt index.json -> ERROR (ready == false, exit 1).
    fs::write(store.join("reproducers").join("index.json"), "{corrupt").unwrap();
    let out_err = cli.run_args(&[
        "ready".into(),
        "--json".into(),
        "--project-root".into(),
        project.to_string_lossy().into_owned(),
        "--store-dir".into(),
        store.to_string_lossy().into_owned(),
    ]);
    assert_eq!(out_err.exit_code, 1);
    let j3 = JsonValue::parse(&out_err.stdout).unwrap();
    assert_eq!(j3.get("ready").and_then(JsonValue::as_bool), Some(false));
    assert_eq!(j3.get("health").and_then(JsonValue::as_str), Some("ERROR"));
}

#[test]
fn compact_shaping_enforces_2kb_budget_with_verbose_override() {
    let mut repros = Vec::new();
    for i in 0..25 {
        repros.push(ReproducerRecord {
            id: format!("div-{i:03}"),
            input_sha256: format!("sha256:{}", sha256_hex(format!("in-{i}").as_bytes())),
            minimized_input_path: format!("/tmp/store/reproducers/div-{i:03}.bin"),
            original_bytes: 512,
            minimized_bytes: 4,
            shrink_steps: 12,
            ref_exit_code: 0,
            target_exit_code: 1,
            diff_summary: format!("ref exited 0; target exited 1 on divergence case {i}"),
        });
    }
    let receipt = DivergenceReceipt {
        schema_version: 1,
        tool: "bilanx".to_string(),
        git_commit: Some("a".repeat(40)),
        git_tree: Some("b".repeat(40)),
        mode: RunMode::DualBinary,
        compare: "bytes".to_string(),
        seed: 77,
        cases_executed: 1000,
        divergences_found: 25,
        status: ReceiptStatus::Fail,
        reproducers: repros,
        tool_ledger: vec![LedgerItem::new(
            "dual-binary",
            ToolLedgerState::Pass,
            "1000 cases executed",
        )],
    };

    let compact = receipt.to_json_shaped(false);
    assert!(
        compact.serialized.len() <= DEFAULT_MAX_BYTES,
        "compact len={} exceeded {}",
        compact.serialized.len(),
        DEFAULT_MAX_BYTES
    );
    assert!(compact.truncated);
    assert!(compact.truncated_count > 0);
    assert!(compact.verbose_hint.is_some());

    let verbose = receipt.to_json_shaped(true);
    assert!(!verbose.truncated);
    assert_eq!(verbose.truncated_count, 0);
    assert!(verbose.serialized.len() > DEFAULT_MAX_BYTES);
    assert_eq!(
        verbose
            .value
            .get("reproducers")
            .and_then(JsonValue::as_array)
            .map(|a| a.len()),
        Some(25)
    );
}

#[test]
fn git_tree_stamping_captures_dirty_worktree_without_mutating_git_index() {
    if probe_binary("git") != ToolLedgerState::Pass {
        return;
    }
    let tmp = TempDir::new("git-stamp");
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
    fs::write(repo.join("hello.txt"), "v1\n").unwrap();
    run_git(&["add", "hello.txt"]);
    run_git(&["commit", "-q", "-m", "initial"]);

    let index_path = repo.join(".git").join("index");
    let index_before = fs::read(&index_path).expect("read .git/index");
    let hash_before = sha256_hex(&index_before);

    // Stamp clean tree first.
    let (commit1, tree_clean, ledger1) = DivergenceReceipt::stamp_git_provenance(&repo);
    assert_eq!(ledger1.status, ToolLedgerState::Pass);
    assert_eq!(commit1.as_deref().map(str::len), Some(40));
    assert_eq!(tree_clean.as_deref().map(str::len), Some(40));

    // Standalone `.bilanx/` artifacts must NOT alter `git_tree` even without `.gitignore`.
    let bilanx_dir = repo.join(".bilanx").join("receipts");
    fs::create_dir_all(&bilanx_dir).unwrap();
    fs::write(bilanx_dir.join("latest.json"), "{}\n").unwrap();
    let (_, tree_with_bilanx, _) = DivergenceReceipt::stamp_git_provenance(&repo);
    assert_eq!(
        tree_with_bilanx, tree_clean,
        ".bilanx/ must be excluded from temp-index git_tree"
    );

    // Create an untracked dirty file and stamp again — git_tree must change while .git/index is untouched!
    fs::write(repo.join("dirty.txt"), "untracked change\n").unwrap();
    let (commit2, tree_dirty, ledger2) = DivergenceReceipt::stamp_git_provenance(&repo);
    assert_eq!(ledger2.status, ToolLedgerState::Pass);
    assert_eq!(commit1, commit2);
    assert_ne!(
        tree_clean, tree_dirty,
        "dirty worktree must change git_tree"
    );

    let index_after = fs::read(&index_path).expect("read .git/index after");
    assert_eq!(
        sha256_hex(&index_after),
        hash_before,
        ".git/index MUST NOT be modified by provenance stamping"
    );
}

#[test]
fn mcp_server_exposes_exact_four_tools_and_enforces_readonly_policy() {
    let handler = BilanxMcpHandler::new();

    // Initialize handshake.
    let init = handle_jsonrpc_line(
        &handler,
        Access::ReadWrite,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
    )
    .unwrap();
    assert!(init.contains("\"bilanx\""), "init={init}");

    // tools/list in ReadWrite exposes strictly 4 tools (never `promote`).
    let list_rw = handle_jsonrpc_line(
        &handler,
        Access::ReadWrite,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
    )
    .unwrap();
    let j_rw = JsonValue::parse(&list_rw).unwrap();
    let tools = j_rw
        .get("result")
        .and_then(|r| r.get("tools"))
        .and_then(JsonValue::as_array)
        .unwrap();
    let names: Vec<&str> = tools
        .iter()
        .filter_map(|t| t.get("name").and_then(JsonValue::as_str))
        .collect();
    assert_eq!(
        names,
        vec!["bilanx_ready", "bilanx_run", "bilanx_replay", "bilanx_fuzz"]
    );

    // tools/list in ReadOnly exposes only read-only tools and denies bilanx_run (-32003).
    let list_ro = handle_jsonrpc_line(
        &handler,
        Access::ReadOnly,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
    )
    .unwrap();
    assert!(list_ro.contains("bilanx_ready"));
    assert!(list_ro.contains("bilanx_replay"));
    assert!(!list_ro.contains("bilanx_run"));
    assert!(!list_ro.contains("bilanx_fuzz"));

    let denied = handle_jsonrpc_line(
        &handler,
        Access::ReadOnly,
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"bilanx_run","arguments":{"ref_cmd":"a","target_cmd":"b"}}}"#,
    )
    .unwrap();
    assert!(denied.contains("-32003"), "denied={denied}");
}

#[test]
fn mcp_tools_execute_end_to_end_and_replay_enforces_wait_ms_deadline() {
    let tmp = TempDir::new("mcp-e2e");
    let project = tmp.path().join("repo");
    let store = tmp.path().join("store");
    fs::create_dir_all(&project).unwrap();

    // Build a slow helper binary to prove bounded wait_ms in replay.
    let rs = tmp.path().join("slow_echo.rs");
    fs::write(
        &rs,
        r#"
        use std::thread;
        use std::time::Duration;
        fn main() {
            thread::sleep(Duration::from_millis(600));
            print!("ok");
        }
        "#,
    )
    .unwrap();
    let exe = if cfg!(windows) {
        "slow_echo.exe"
    } else {
        "slow_echo"
    };
    let slow_bin = tmp.path().join(exe);
    let mut cmd = Command::new("rustc");
    cmd.args(["--edition=2021", "-C", "debuginfo=0"]);
    if cfg!(all(windows, target_env = "gnu")) {
        cmd.args(["-C", "link-self-contained=yes"]);
    }
    assert!(cmd
        .arg("-o")
        .arg(&slow_bin)
        .arg(&rs)
        .status()
        .unwrap()
        .success());

    let corpus = RegressionCorpus::new(store.clone());
    corpus
        .save_reproducer(b"case1", 5, 1, 0, 1, "seed1")
        .unwrap();
    corpus
        .save_reproducer(b"case2", 5, 1, 0, 1, "seed2")
        .unwrap();

    let handler = BilanxMcpHandler::with_store_dir(store.clone());
    let replay_req = JsonValue::object(vec![
        ("jsonrpc", JsonValue::Str("2.0".into())),
        ("id", JsonValue::Int(10)),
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
                                slow_bin.to_string_lossy().into_owned(),
                            )]),
                        ),
                        (
                            "target_cmd",
                            JsonValue::Array(vec![JsonValue::Str(
                                slow_bin.to_string_lossy().into_owned(),
                            )]),
                        ),
                        ("wait_ms", JsonValue::Int(200)),
                        ("case_timeout_ms", JsonValue::Int(150)),
                        (
                            "project_root",
                            JsonValue::Str(project.to_string_lossy().into_owned()),
                        ),
                    ]),
                ),
            ]),
        ),
    ])
    .to_json_string();

    let resp = handle_jsonrpc_line(&handler, Access::ReadOnly, &replay_req).unwrap();
    let parsed = JsonValue::parse(&resp).unwrap();
    let body_text = parsed
        .get("result")
        .and_then(|r| r.get("content"))
        .and_then(JsonValue::as_array)
        .and_then(|a| a.first())
        .and_then(|c| c.get("text"))
        .and_then(JsonValue::as_str)
        .expect("mcp text content");
    assert!(body_text.len() <= DEFAULT_MAX_BYTES);
    let receipt = JsonValue::parse(body_text).expect("valid receipt json");
    assert_eq!(
        receipt.get("status").and_then(JsonValue::as_str),
        Some("fail")
    );
    // MCP `bilanx_replay` (`read_only_hint: true`) must perform ZERO disk writes.
    assert!(!store.join("receipts").exists());
    assert!(!project.join(".bilanx").exists());

    // Strict MCP argument validation rejects blank/wrong-typed params (no silent fallback).
    for bad_call in [
        r#"{"jsonrpc":"2.0","id":20,"method":"tools/call","params":{"name":"bilanx_ready","arguments":{"project_root":""}}}"#,
        r#"{"jsonrpc":"2.0","id":21,"method":"tools/call","params":{"name":"bilanx_ready","arguments":{"project_root":"   "}}}"#,
        r#"{"jsonrpc":"2.0","id":22,"method":"tools/call","params":{"name":"bilanx_ready","arguments":{"project_root":123}}}"#,
        r#"{"jsonrpc":"2.0","id":23,"method":"tools/call","params":{"name":"bilanx_ready","arguments":{"allow_home_root":"yes"}}}"#,
        r#"{"jsonrpc":"2.0","id":24,"method":"tools/call","params":{"name":"bilanx_run","arguments":{"ref_cmd":"a","target_cmd":"b","cases":-1}}}"#,
        r#"{"jsonrpc":"2.0","id":25,"method":"tools/call","params":{"name":"bilanx_replay","arguments":{"ref_cmd":"a","target_cmd":"b","wait_ms":"bad"}}}"#,
    ] {
        let r = handle_jsonrpc_line(&handler, Access::ReadWrite, bad_call).unwrap();
        assert!(r.contains("invalid_params"), "expected invalid_params: {r}");
    }
}

#[test]
fn b_p2_5_bilanx_mcp_rejects_unknown_cli_args_with_exit_2_without_hanging() {
    let mcp_bin = env!("CARGO_BIN_EXE_bilanx-mcp");
    let cases: &[(&[&str], i32)] = &[
        (&["--bogus"], 2),
        (&["extra"], 2),
        (&["--read-only", "--bogus"], 2),
        (&["--read-only", "--read-only"], 2),
        (&["--version", "--extra"], 2),
        (&["--version"], 0),
        (&["-V"], 0),
        (&["--help"], 0),
        (&["-h"], 0),
    ];
    for &(args, expect_code) in cases {
        let mut child = Command::new(mcp_bin)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let _keep_open = child.stdin.take();
        let started = Instant::now();
        let status = loop {
            if let Some(st) = child.try_wait().unwrap() {
                break st;
            }
            assert!(
                started.elapsed() <= Duration::from_secs(3),
                "bilanx-mcp {args:?} hung"
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(status.code(), Some(expect_code), "args={args:?}");
        let out = child.wait_with_output().unwrap();
        assert!(if expect_code == 2 {
            !out.stderr.is_empty()
        } else {
            !out.stdout.is_empty()
        });
    }
}
