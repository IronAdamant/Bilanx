//! Deterministic mock-CLI integration tests for `proptest` and `cargo-fuzz` adapters:
//! seed propagation, offline time-bounded arguments, crash harvesting into external
//! corpus with `input_sha256`, zero-case fail-closed rejection, and honest 5-state
//! `NOT_INSTALLED` / `UNSUPPORTED_ENV` ledger reporting.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use bilanx::adapters::cargo_fuzz::{CargoFuzzAdapter, CargoFuzzConfig};
use bilanx::adapters::proptest::{ProptestAdapter, ProptestConfig};
use bilanx::corpus::RegressionCorpus;
use bilanx::receipt::{ReceiptStatus, RunMode};
use bilanx::velum::crypto::{id_hex, sha256_hex};
use bilanx::velum::os_tools::ToolLedgerState;

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let dir = env::temp_dir().join(format!("bilanx-adapt-{prefix}-{}", id_hex(6)));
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

fn compile_mock(dir: &Path, name: &str, src: &str) -> PathBuf {
    let rs = dir.join(format!("{name}.rs"));
    fs::write(&rs, src).unwrap();
    let exe = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    let bin = dir.join(exe);
    let mut cmd = Command::new("rustc");
    cmd.args(["--edition=2021", "-C", "debuginfo=0"]);
    if cfg!(all(windows, target_env = "gnu")) {
        cmd.args(["-C", "link-self-contained=yes"]);
    }
    let st = cmd.arg("-o").arg(&bin).arg(&rs).status().unwrap();
    assert!(st.success(), "rustc failed for {name}");
    bin
}

#[test]
fn proptest_adapter_passes_with_seed_fails_on_zero_cases_and_captures_failure() {
    let tmp = TempDir::new("proptest");
    let project = tmp.path().join("repo");
    let store = tmp.path().join("store");
    fs::create_dir_all(&project).unwrap();
    fs::write(
        project.join("Cargo.toml"),
        "[package]\nname=\"demo\"\nversion=\"0.1.0\"\n",
    )
    .unwrap();
    fs::write(project.join("Cargo.lock"), "version = 4\n").unwrap();

    // 1. Passing mock proptest verifying --offline and PROPTEST_SEED propagation.
    let mock_pass = compile_mock(
        tmp.path(),
        "mock_cargo_pass",
        r#"
        use std::env;
        fn main() {
            let args: Vec<String> = env::args().collect();
            assert!(args.iter().any(|a| a == "--offline"), "missing --offline: {args:?}");
            let sep = args.iter().position(|a| a == "--").expect("missing --");
            assert_eq!(args.get(sep + 1).map(String::as_str), Some("prop_"));
            let seed = env::var("PROPTEST_SEED").expect("missing PROPTEST_SEED");
            assert!(!seed.is_empty());
            println!("running 2 tests");
            println!("proptest: executed 256 cases");
            println!("test result: ok. 2 passed; 0 failed; 0 ignored;");
        }
        "#,
    );

    let corpus = RegressionCorpus::new(store.clone());
    let pass_receipt = ProptestAdapter.run(
        &ProptestConfig {
            project_root: project.clone(),
            seed: 4242,
            filter: Some("prop_".to_string()),
            timeout_secs: 15,
            cargo_bin: Some(mock_pass.to_string_lossy().into_owned()),
        },
        &corpus,
    );
    assert_eq!(pass_receipt.mode, RunMode::Proptest);
    assert_eq!(pass_receipt.status, ReceiptStatus::Pass);
    assert_eq!(pass_receipt.cases_executed, 256);
    assert_eq!(pass_receipt.divergences_found, 0);
    assert_eq!(pass_receipt.tool_ledger[0].status, ToolLedgerState::Pass);

    // 2. Zero-case mock proptest MUST FAIL CLOSED.
    let mock_zero = compile_mock(
        tmp.path(),
        "mock_cargo_zero",
        r#"fn main() { println!("test result: ok. 0 passed; 0 failed; 0 ignored;"); }"#,
    );
    let zero_receipt = ProptestAdapter.run(
        &ProptestConfig {
            project_root: project.clone(),
            seed: 4242,
            filter: None,
            timeout_secs: 15,
            cargo_bin: Some(mock_zero.to_string_lossy().into_owned()),
        },
        &corpus,
    );
    assert_eq!(zero_receipt.status, ReceiptStatus::Fail);
    assert_eq!(zero_receipt.cases_executed, 0);
    assert_eq!(zero_receipt.tool_ledger[0].status, ToolLedgerState::Fail);

    // 3. Failing mock proptest saves minimal failing input.
    let mock_fail = compile_mock(
        tmp.path(),
        "mock_cargo_fail",
        r#"
        fn main() {
            println!("minimal failing input: x = -1");
            println!("test result: FAILED. 0 passed; 1 failed; 0 ignored;");
            std::process::exit(101);
        }
        "#,
    );
    let fail_receipt = ProptestAdapter.run(
        &ProptestConfig {
            project_root: project,
            seed: 99,
            filter: None,
            timeout_secs: 15,
            cargo_bin: Some(mock_fail.to_string_lossy().into_owned()),
        },
        &corpus,
    );
    assert_eq!(fail_receipt.status, ReceiptStatus::Fail);
    assert_eq!(fail_receipt.divergences_found, 1);
    assert_eq!(fail_receipt.reproducers.len(), 1);
    assert_eq!(
        fail_receipt.reproducers[0].input_sha256,
        format!("sha256:{}", sha256_hex(b"x = -1"))
    );

    // 4. Dash-prefixed proptest filter fails closed without executing cargo.
    let bad_filter = ProptestAdapter.run(
        &ProptestConfig {
            project_root: tmp.path().join("repo"),
            seed: 99,
            filter: Some("--release".to_string()),
            timeout_secs: 15,
            cargo_bin: Some(mock_pass.to_string_lossy().into_owned()),
        },
        &corpus,
    );
    assert_eq!(bad_filter.status, ReceiptStatus::Fail);
    assert_eq!(bad_filter.cases_executed, 0);
}

#[test]
fn cargo_fuzz_adapter_reports_missing_unsupported_harvests_crashes_and_refuses_zero_runs() {
    let tmp = TempDir::new("fuzz");
    let project = tmp.path().join("repo");
    let store = tmp.path().join("store");
    fs::create_dir_all(&project).unwrap();
    let corpus = RegressionCorpus::new(store);

    // 1. Missing cargo-fuzz -> honest NOT_INSTALLED.
    let mock_missing = compile_mock(
        tmp.path(),
        "mock_fuzz_missing",
        r#"fn main() { eprintln!("error: no such command: `fuzz`"); std::process::exit(101); }"#,
    );
    let r_missing = CargoFuzzAdapter.run(
        &CargoFuzzConfig {
            project_root: project.clone(),
            target: "decode_frame".to_string(),
            max_seconds: 5,
            max_runs: 100,
            cargo_bin: Some(mock_missing.to_string_lossy().into_owned()),
        },
        &corpus,
    );
    assert_eq!(r_missing.status, ReceiptStatus::Fail);
    assert_eq!(r_missing.cases_executed, 0);
    assert_eq!(r_missing.tool_ledger[0].tool, "cargo-fuzz");
    assert_eq!(
        r_missing.tool_ledger[0].status,
        ToolLedgerState::NotInstalled
    );

    // 2. Unsupported env (nightly/sanitizer unavailable) -> honest UNSUPPORTED_ENV.
    let mock_unsup = compile_mock(
        tmp.path(),
        "mock_fuzz_unsup",
        r#"fn main() { eprintln!("error: nightly toolchain required for sanitizer"); std::process::exit(1); }"#,
    );
    let r_unsup = CargoFuzzAdapter.run(
        &CargoFuzzConfig {
            project_root: project.clone(),
            target: "decode_frame".to_string(),
            max_seconds: 5,
            max_runs: 100,
            cargo_bin: Some(mock_unsup.to_string_lossy().into_owned()),
        },
        &corpus,
    );
    assert_eq!(r_unsup.status, ReceiptStatus::Fail);
    assert_eq!(
        r_unsup.tool_ledger[0].status,
        ToolLedgerState::UnsupportedEnv
    );

    // 3. Offline time-bounded crash-discovering mock harvests crash artifact with input_sha256.
    let mock_crash = compile_mock(
        tmp.path(),
        "mock_fuzz_crash",
        r##"
        use std::env;
        use std::fs;
        fn main() {
            let args: Vec<String> = env::args().collect();
            if args.get(2).map(String::as_str) == Some("--version") {
                println!("cargo-fuzz 0.13.0");
                return;
            }
            assert_eq!(env::var("CARGO_NET_OFFLINE").as_deref(), Ok("true"));
            assert!(args.iter().any(|a| a == "-max_total_time=10"));
            assert!(args.iter().any(|a| a == "-runs=500"));
            let prefix = args
                .iter()
                .find_map(|a| a.strip_prefix("-artifact_prefix="))
                .expect("missing -artifact_prefix");
            fs::write(format!("{prefix}crash-deadbeef"), b"\xde\xad\xbe\xef").unwrap();
            eprintln!("#120\tDONE cov: 42");
            eprintln!("Done 120 runs in 1 second(s)");
            std::process::exit(77);
        }
        "##,
    );
    let r_crash = CargoFuzzAdapter.run(
        &CargoFuzzConfig {
            project_root: project.clone(),
            target: "decode_frame".to_string(),
            max_seconds: 10,
            max_runs: 500,
            cargo_bin: Some(mock_crash.to_string_lossy().into_owned()),
        },
        &corpus,
    );
    assert_eq!(r_crash.mode, RunMode::CargoFuzz);
    assert_eq!(r_crash.status, ReceiptStatus::Fail);
    assert_eq!(r_crash.cases_executed, 120);
    assert_eq!(r_crash.divergences_found, 1);
    assert_eq!(r_crash.reproducers.len(), 1);
    assert_eq!(
        r_crash.reproducers[0].input_sha256,
        format!("sha256:{}", sha256_hex(b"\xde\xad\xbe\xef"))
    );

    // 4. Zero-run fuzz campaign MUST FAIL CLOSED.
    let mock_zero = compile_mock(
        tmp.path(),
        "mock_fuzz_zero",
        r#"
        use std::env;
        fn main() {
            let args: Vec<String> = env::args().collect();
            if args.get(2).map(String::as_str) == Some("--version") {
                println!("cargo-fuzz 0.13.0");
                return;
            }
            eprintln!("Done 0 runs in 0 second(s)");
        }
        "#,
    );
    let r_zero = CargoFuzzAdapter.run(
        &CargoFuzzConfig {
            project_root: project,
            target: "decode_frame".to_string(),
            max_seconds: 5,
            max_runs: 100,
            cargo_bin: Some(mock_zero.to_string_lossy().into_owned()),
        },
        &corpus,
    );
    assert_eq!(r_zero.status, ReceiptStatus::Fail);
    assert_eq!(r_zero.cases_executed, 0);

    // 5. Clean subsequent fuzz run against SAME store MUST PASS (no stale crash poisoning).
    let mock_clean = compile_mock(
        tmp.path(),
        "mock_fuzz_clean",
        r#"
        use std::env;
        fn main() {
            let args: Vec<String> = env::args().collect();
            if args.get(2).map(String::as_str) == Some("--version") {
                println!("cargo-fuzz 0.13.0");
                return;
            }
            eprintln!("Done 500 runs in 1 second(s)");
        }
        "#,
    );
    let r_clean = CargoFuzzAdapter.run(
        &CargoFuzzConfig {
            project_root: tmp.path().join("repo"),
            target: "decode_frame".to_string(),
            max_seconds: 5,
            max_runs: 500,
            cargo_bin: Some(mock_clean.to_string_lossy().into_owned()),
        },
        &corpus,
    );
    assert_eq!(r_clean.status, ReceiptStatus::Pass);
    assert_eq!(r_clean.cases_executed, 500);
    assert_eq!(r_clean.divergences_found, 0);
    assert!(r_clean.reproducers.is_empty());

    // 6. Explicit max_runs == 0 or max_seconds == 0 fails closed.
    let r_zero_budget = CargoFuzzAdapter.run(
        &CargoFuzzConfig {
            project_root: tmp.path().join("repo"),
            target: "decode_frame".to_string(),
            max_seconds: 0,
            max_runs: 100,
            cargo_bin: Some(mock_clean.to_string_lossy().into_owned()),
        },
        &corpus,
    );
    assert_eq!(r_zero_budget.status, ReceiptStatus::Fail);
    assert_eq!(r_zero_budget.cases_executed, 0);

    // 7. B3: Leading-dash `--target` flag injection MUST be rejected before `--`.
    for bad_target in ["--help", "-h", "--sanitizer=none", "--target-dir=evil"] {
        let r_bad = CargoFuzzAdapter.run(
            &CargoFuzzConfig {
                project_root: tmp.path().join("repo"),
                target: bad_target.to_string(),
                max_seconds: 5,
                max_runs: 100,
                cargo_bin: Some(mock_clean.to_string_lossy().into_owned()),
            },
            &corpus,
        );
        assert_eq!(
            r_bad.status,
            ReceiptStatus::Fail,
            "target '{bad_target}' must fail closed"
        );
        assert_eq!(r_bad.cases_executed, 0);
        assert!(r_bad.tool_ledger[0]
            .evidence
            .contains("invalid fuzz target name"));
    }

    // 8. B2: Extreme max_seconds == u64::MAX must never panic on Instant overflow.
    let r_max = CargoFuzzAdapter.run(
        &CargoFuzzConfig {
            project_root: tmp.path().join("repo"),
            target: "decode_frame".to_string(),
            max_seconds: u64::MAX,
            max_runs: 500,
            cargo_bin: Some(mock_clean.to_string_lossy().into_owned()),
        },
        &corpus,
    );
    assert_eq!(r_max.status, ReceiptStatus::Pass);
    assert_eq!(r_max.cases_executed, 500);
}

#[test]
fn b2_and_b4_proptest_zero_timeout_fails_closed_and_u64_max_never_panics() {
    let tmp = TempDir::new("proptest-b2-b4");
    let project = tmp.path().join("repo");
    let store = tmp.path().join("store");
    fs::create_dir_all(&project).unwrap();
    fs::write(
        project.join("Cargo.toml"),
        "[package]\nname=\"demo\"\nversion=\"0.1.0\"\n",
    )
    .unwrap();
    let mock_pass = compile_mock(
        tmp.path(),
        "mock_pt_ok",
        r#"fn main() { println!("test result: ok. 2 passed; 0 failed; 0 ignored;"); }"#,
    );
    let corpus = RegressionCorpus::new(store);

    // B4: timeout_secs == 0 MUST fail closed without running tests.
    let r_zero = ProptestAdapter.run(
        &ProptestConfig {
            project_root: project.clone(),
            seed: 1,
            filter: None,
            timeout_secs: 0,
            cargo_bin: Some(mock_pass.to_string_lossy().into_owned()),
        },
        &corpus,
    );
    assert_eq!(r_zero.status, ReceiptStatus::Fail);
    assert_eq!(r_zero.cases_executed, 0);
    assert!(r_zero.tool_ledger[0].evidence.contains("timeout_secs == 0"));

    // B2: timeout_secs == u64::MAX MUST NOT panic on Instant::now() + timeout.
    let r_max = ProptestAdapter.run(
        &ProptestConfig {
            project_root: project,
            seed: 1,
            filter: None,
            timeout_secs: u64::MAX,
            cargo_bin: Some(mock_pass.to_string_lossy().into_owned()),
        },
        &corpus,
    );
    assert_eq!(r_max.status, ReceiptStatus::Pass);
    assert_eq!(r_max.cases_executed, 2);
}
