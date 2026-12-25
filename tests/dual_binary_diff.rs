//! Integration tests for dual-binary differential equivalence, bounded shrinking,
//! SHA-256 persistence, replay FAIL -> PASS transition, compare modes, promote,
//! and unconditional `cases_executed == 0 -> FAIL`.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use bilanx::cli::CliRunner;
use bilanx::compare::CompareMode;
use bilanx::corpus::RegressionCorpus;
use bilanx::dual_runner::{split_command_argv, DualBinaryRunner, DualRunConfig, ReplayConfig};
use bilanx::mutator::GeneratorMode;
use bilanx::receipt::ReceiptStatus;
use bilanx::velum::crypto::{id_hex, sha256_hex};
use bilanx::velum::json::JsonValue;

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let dir = env::temp_dir().join(format!("bilanx-test-{prefix}-{}", id_hex(6)));
        fs::create_dir_all(&dir).expect("create temp test dir");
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
    let status = cmd
        .arg("-o")
        .arg(&bin_path)
        .arg(&rs_path)
        .status()
        .expect("spawn rustc for test fixture");
    assert!(status.success(), "rustc failed compiling {name}");
    bin_path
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
fn catches_1byte_divergence_shrinks_persists_and_replays_fail_to_pass() {
    let tmp = TempDir::new("diff-replay");
    let project = tmp.path().join("repo");
    let store = tmp.path().join("ext-store");
    let seeds = tmp.path().join("seeds");
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(&seeds).unwrap();

    // Seed payload has 199 padding bytes surrounding the single trigger byte 0x42.
    let mut padded = vec![b'a'; 100];
    padded.push(0x42);
    padded.extend_from_slice(&[b'z'; 99]);
    fs::write(seeds.join("seed-001.bin"), &padded).unwrap();

    let ref_bin = compile_helper_bin(tmp.path(), "ref_echo", REF_ECHO_SRC);
    let buggy_bin = compile_helper_bin(tmp.path(), "buggy_target", BUGGY_0X42_SRC);

    let corpus = RegressionCorpus::new(store.clone());
    let runner = DualBinaryRunner::new(project.clone(), corpus.clone());
    let mut cfg = DualRunConfig::new(
        vec![ref_bin.to_string_lossy().into_owned()],
        vec![buggy_bin.to_string_lossy().into_owned()],
    );
    cfg.cases = 10;
    cfg.seed = 12345;
    cfg.generator = GeneratorMode::Corpus;
    cfg.corpus_dir = Some(seeds);

    let receipt = runner.run(&cfg);
    assert_eq!(receipt.status, ReceiptStatus::Fail);
    assert!(receipt.cases_executed >= 1);
    assert!(receipt.divergences_found >= 1);
    assert_eq!(receipt.reproducers.len(), 1);

    let rep = &receipt.reproducers[0];
    let expected_sha = format!("sha256:{}", sha256_hex(&[0x42]));
    assert_eq!(rep.input_sha256, expected_sha);
    assert_eq!(rep.original_bytes, 200);
    assert_eq!(rep.minimized_bytes, 1);
    assert_eq!(rep.ref_exit_code, 0);
    assert_eq!(rep.target_exit_code, 1);
    assert!(rep.diff_summary.contains("ref exited 0"));
    assert_eq!(fs::read(&rep.minimized_input_path).unwrap(), vec![0x42]);

    // Replay against buggy binary MUST FAIL (exit 1).
    let replay_fail = runner.replay(&ReplayConfig::new(
        vec![ref_bin.to_string_lossy().into_owned()],
        vec![buggy_bin.to_string_lossy().into_owned()],
    ));
    assert_eq!(replay_fail.status, ReceiptStatus::Fail);
    assert_eq!(replay_fail.cases_executed, 1);
    assert_eq!(replay_fail.divergences_found, 1);

    // Fix target (now matches reference) -> replay transitions cleanly FAIL -> PASS!
    let replay_pass = runner.replay(&ReplayConfig::new(
        vec![ref_bin.to_string_lossy().into_owned()],
        vec![ref_bin.to_string_lossy().into_owned()],
    ));
    assert_eq!(replay_pass.status, ReceiptStatus::Pass);
    assert!(replay_pass.is_pass());
    assert_eq!(replay_pass.cases_executed, 1);
    assert_eq!(replay_pass.divergences_found, 0);

    // Promote CLI copies single minimized reproducer via create_new (refuses overwrite).
    let cli = CliRunner;
    let p_args: Vec<String> = [
        "promote",
        "--id",
        &rep.id,
        "--project-root",
        &project.to_string_lossy(),
        "--store-dir",
        &store.to_string_lossy(),
        "--json",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect();
    let first_promote = cli.run_args(&p_args);
    assert_eq!(
        first_promote.exit_code, 0,
        "stderr={}",
        first_promote.stderr
    );
    assert_eq!(
        fs::read(project.join("tests/corpus").join(format!("{}.bin", rep.id))).unwrap(),
        vec![0x42]
    );
    let second_promote = cli.run_args(&p_args);
    assert_eq!(second_promote.exit_code, 1, "promote must refuse overwrite");
}

#[test]
fn compare_modes_bytes_text_lf_and_canonical_json_behave_accurately() {
    let tmp = TempDir::new("cmp-modes");
    let project = tmp.path().join("repo");
    let store = tmp.path().join("store");
    fs::create_dir_all(&project).unwrap();

    let crlf_bin = compile_helper_bin(
        tmp.path(),
        "emit_crlf",
        r#"fn main() { print!("alpha\r\nbeta\r\n"); }"#,
    );
    let lf_bin = compile_helper_bin(
        tmp.path(),
        "emit_lf",
        r#"fn main() { print!("alpha\nbeta\n"); }"#,
    );
    let json_a = compile_helper_bin(
        tmp.path(),
        "emit_json_a",
        r#"fn main() { print!("{{\"b\":2,\"a\":[1,true]}}"); }"#,
    );
    let json_b = compile_helper_bin(
        tmp.path(),
        "emit_json_b",
        r#"fn main() { println!("{{\n  \"a\": [1, true],\n  \"b\": 2\n}}"); }"#,
    );
    let json_bad = compile_helper_bin(
        tmp.path(),
        "emit_json_bad",
        r#"fn main() { print!("{{not-valid-json"); }"#,
    );

    let runner = DualBinaryRunner::new(project.clone(), RegressionCorpus::new(store));

    // CRLF vs LF: bytes fails, text-lf passes.
    let mut bytes_cfg = DualRunConfig::new(
        vec![crlf_bin.to_string_lossy().into_owned()],
        vec![lf_bin.to_string_lossy().into_owned()],
    );
    bytes_cfg.cases = 2;
    bytes_cfg.compare = CompareMode::Bytes;
    assert_eq!(runner.run(&bytes_cfg).status, ReceiptStatus::Fail);

    bytes_cfg.compare = CompareMode::TextLf;
    let lf_res = runner.run(&bytes_cfg);
    assert_eq!(lf_res.status, ReceiptStatus::Pass);
    assert_eq!(lf_res.cases_executed, 2);

    // JSON key-order & whitespace: bytes fails, canonical-json passes.
    let mut json_cfg = DualRunConfig::new(
        vec![json_a.to_string_lossy().into_owned()],
        vec![json_b.to_string_lossy().into_owned()],
    );
    json_cfg.cases = 2;
    json_cfg.compare = CompareMode::Bytes;
    assert_eq!(runner.run(&json_cfg).status, ReceiptStatus::Fail);

    json_cfg.compare = CompareMode::CanonicalJson;
    assert_eq!(runner.run(&json_cfg).status, ReceiptStatus::Pass);

    // Valid JSON vs invalid JSON MUST fail immediately.
    let mut bad_cfg = DualRunConfig::new(
        vec![json_a.to_string_lossy().into_owned()],
        vec![json_bad.to_string_lossy().into_owned()],
    );
    bad_cfg.cases = 1;
    bad_cfg.compare = CompareMode::CanonicalJson;
    let bad_res = runner.run(&bad_cfg);
    assert_eq!(bad_res.status, ReceiptStatus::Fail);
    assert!(bad_res.reproducers[0].diff_summary.contains("invalid JSON"));
}

#[test]
fn zero_cases_and_empty_replay_fail_closed_and_placeholder_input_works() {
    let tmp = TempDir::new("fail-closed");
    let project = tmp.path().join("repo");
    let store = tmp.path().join("store");
    fs::create_dir_all(&project).unwrap();

    let echo_file = compile_helper_bin(
        tmp.path(),
        "echo_file",
        r#"
        use std::env;
        use std::fs;
        use std::io::{self, Write};
        fn main() {
            let p = env::args().nth(1).unwrap();
            let data = fs::read(p).unwrap();
            io::stdout().write_all(&data).unwrap();
        }
        "#,
    );
    let bin_str = echo_file.to_string_lossy().into_owned();
    let cli = CliRunner;

    // --cases 0 fails closed with exit 1.
    let zero_out = cli.run_args(&[
        "run".into(),
        "--ref-cmd".into(),
        format!("\"{bin_str}\" {{input}}"),
        "--target-cmd".into(),
        format!("\"{bin_str}\" {{input}}"),
        "--cases".into(),
        "0".into(),
        "--project-root".into(),
        project.to_string_lossy().into_owned(),
        "--store-dir".into(),
        store.to_string_lossy().into_owned(),
        "--json".into(),
    ]);
    assert_eq!(zero_out.exit_code, 1);
    let parsed = JsonValue::parse(&zero_out.stdout).expect("valid json");
    assert_eq!(
        parsed.get("cases_executed").and_then(JsonValue::as_u64),
        Some(0)
    );
    assert_eq!(
        parsed.get("status").and_then(JsonValue::as_str),
        Some("fail")
    );

    // Empty corpus replay fails closed with exit 1.
    let empty_replay = cli.run_args(&[
        "replay".into(),
        "--ref-cmd".into(),
        format!("\"{bin_str}\" {{input}}"),
        "--target-cmd".into(),
        format!("\"{bin_str}\" {{input}}"),
        "--project-root".into(),
        project.to_string_lossy().into_owned(),
        "--store-dir".into(),
        store.to_string_lossy().into_owned(),
        "--json".into(),
    ]);
    assert_eq!(empty_replay.exit_code, 1);

    // {input} temp-file mode passes when binaries agree.
    let ok_out = cli.run_args(&[
        "run".into(),
        "--ref-cmd".into(),
        format!("\"{bin_str}\" {{input}}"),
        "--target-cmd".into(),
        format!("\"{bin_str}\" {{input}}"),
        "--cases".into(),
        "4".into(),
        "--seed".into(),
        "7".into(),
        "--project-root".into(),
        project.to_string_lossy().into_owned(),
        "--store-dir".into(),
        store.to_string_lossy().into_owned(),
        "--json".into(),
    ]);
    assert_eq!(
        ok_out.exit_code, 0,
        "out={} err={}",
        ok_out.stdout, ok_out.stderr
    );

    // Argv splitter preserves Windows backslashes and quotes without shell invocation.
    let split =
        split_command_argv(r#""C:\Program Files\My App\tool.exe" --flag 'hello world' D:\a\b"#)
            .unwrap();
    assert_eq!(
        split,
        vec![
            r"C:\Program Files\My App\tool.exe",
            "--flag",
            "hello world",
            r"D:\a\b"
        ]
    );

    // Explicit --max-seconds 0 fails closed; --seed > i64::MAX rejected with exit 2.
    let zero_sec = cli.run_args(&[
        "run".into(),
        "--ref-cmd".into(),
        format!("\"{bin_str}\" {{input}}"),
        "--target-cmd".into(),
        format!("\"{bin_str}\" {{input}}"),
        "--cases".into(),
        "5".into(),
        "--max-seconds".into(),
        "0".into(),
        "--project-root".into(),
        project.to_string_lossy().into_owned(),
        "--store-dir".into(),
        store.to_string_lossy().into_owned(),
        "--json".into(),
    ]);
    assert_eq!(zero_sec.exit_code, 1);

    let big_seed = cli.run_args(&[
        "run".into(),
        "--ref-cmd".into(),
        format!("\"{bin_str}\" {{input}}"),
        "--target-cmd".into(),
        format!("\"{bin_str}\" {{input}}"),
        "--seed".into(),
        "18446744073709551615".into(),
        "--project-root".into(),
        project.to_string_lossy().into_owned(),
    ]);
    assert_eq!(big_seed.exit_code, 2);

    // Promote refuses outside-root absolute non-existent subdirs, `..`, and symlink escapes.
    let corpus = RegressionCorpus::new(store);
    let rec = corpus.save_reproducer(b"x", 1, 1, 0, 1, "d").unwrap();
    let outside = tmp.path().join("outside-target").join("nested");
    assert!(corpus.promote(&rec.id, &project, &outside).is_err());
    assert!(corpus
        .promote(&rec.id, &project, Path::new("../outside"))
        .is_err());
    let link_target = tmp.path().join("symlink-outside");
    fs::create_dir_all(&link_target).unwrap();
    let link_path = project.join("linked_tests");
    #[cfg(unix)]
    let link_res = std::os::unix::fs::symlink(&link_target, &link_path);
    #[cfg(windows)]
    let link_res = std::os::windows::fs::symlink_dir(&link_target, &link_path);
    if link_res.is_ok() {
        assert!(
            corpus
                .promote(&rec.id, &project, Path::new("linked_tests/corpus"))
                .is_err(),
            "promote must refuse symlinked parent + non-existent child subdir"
        );
    }
}
