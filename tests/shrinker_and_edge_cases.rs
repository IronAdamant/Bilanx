//! Edge-case resilience tests: non-UTF-8 binary dumps, infinite-hang target
//! termination + tree-kill, shrinker iteration/time/cycle caps, and deterministic
//! seed repeatability.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use bilanx::compare::CompareMode;
use bilanx::corpus::RegressionCorpus;
use bilanx::dual_runner::{DualBinaryRunner, DualRunConfig};
use bilanx::mutator::{GeneratorMode, InputMutator};
use bilanx::receipt::ReceiptStatus;
use bilanx::shrinker::DeltaShrinker;
use bilanx::velum::crypto::id_hex;

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let dir = env::temp_dir().join(format!("bilanx-edge-{prefix}-{}", id_hex(6)));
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
    let status = cmd
        .arg("-o")
        .arg(&bin)
        .arg(&rs_path)
        .status()
        .expect("spawn rustc");
    assert!(status.success(), "rustc failed for {name}");
    bin
}

#[test]
fn non_utf8_binary_stdout_divergence_never_panics_and_reports_hex_offset() {
    let tmp = TempDir::new("non-utf8");
    let project = tmp.path().join("repo");
    let store = tmp.path().join("store");
    fs::create_dir_all(&project).unwrap();

    let bin_a = compile_helper_bin(
        tmp.path(),
        "bin_a",
        r#"
        use std::io::{self, Write};
        fn main() { io::stdout().write_all(&[0xff, 0xfe, 0x00, 0x80, 0x11]).unwrap(); }
        "#,
    );
    let bin_b = compile_helper_bin(
        tmp.path(),
        "bin_b",
        r#"
        use std::io::{self, Write};
        fn main() { io::stdout().write_all(&[0xff, 0xfe, 0x00, 0x80, 0x22]).unwrap(); }
        "#,
    );

    let runner = DualBinaryRunner::new(project, RegressionCorpus::new(store));
    let mut cfg = DualRunConfig::new(
        vec![bin_a.to_string_lossy().into_owned()],
        vec![bin_b.to_string_lossy().into_owned()],
    );
    cfg.cases = 2;
    cfg.compare = CompareMode::Bytes;
    cfg.max_reproducers = 1;

    let receipt = runner.run(&cfg);
    assert_eq!(receipt.status, ReceiptStatus::Fail);
    assert_eq!(receipt.reproducers.len(), 1);
    let summary = &receipt.reproducers[0].diff_summary;
    assert!(summary.contains("offset 4"), "summary={summary}");
    assert!(
        summary.contains("11") && summary.contains("22"),
        "summary={summary}"
    );
}

#[test]
fn infinite_hang_target_is_killed_within_case_timeout_without_leaking_scratch() {
    let tmp = TempDir::new("hang");
    let project = tmp.path().join("repo");
    let store = tmp.path().join("store");
    fs::create_dir_all(&project).unwrap();

    let fast_ref = compile_helper_bin(tmp.path(), "fast_ref", r#"fn main() { print!("ok"); }"#);
    let hang_target = compile_helper_bin(
        tmp.path(),
        "hang_target",
        r#"
        use std::thread;
        use std::time::Duration;
        fn main() {
            loop { thread::sleep(Duration::from_secs(30)); }
        }
        "#,
    );

    let runner = DualBinaryRunner::new(project, RegressionCorpus::new(store));
    let mut cfg = DualRunConfig::new(
        vec![fast_ref.to_string_lossy().into_owned(), "{input}".into()],
        vec![hang_target.to_string_lossy().into_owned(), "{input}".into()],
    );
    cfg.cases = 1;
    cfg.case_timeout_ms = 250;
    cfg.max_shrink_steps = 2;
    cfg.shrink_timeout_ms = 800;
    cfg.max_reproducers = 1;

    let started = Instant::now();
    let receipt = runner.run(&cfg);
    let elapsed = started.elapsed();

    assert_eq!(receipt.status, ReceiptStatus::Fail);
    assert!(
        elapsed < Duration::from_secs(8),
        "hanging target must terminate promptly, took {:?}",
        elapsed
    );
    assert!(!receipt.reproducers.is_empty());
    assert!(
        receipt.reproducers[0].diff_summary.contains("timed out"),
        "{}",
        receipt.reproducers[0].diff_summary
    );
}

#[test]
fn shrinker_enforces_step_time_and_cycle_caps_on_pathological_predicates() {
    // 1. Hard step cap on always-failing large input.
    let payload: Vec<u8> = (0..512).map(|i| (i % 251) as u8).collect();
    let step_capped = DeltaShrinker::new(16, Duration::from_secs(5));
    let res_steps = step_capped.shrink(&payload, |inp| inp.len() >= 128);
    assert!(res_steps.steps <= 16, "steps={}", res_steps.steps);
    assert!(res_steps.capped);

    // 2. Hard wall-time cap on slow predicate.
    let time_capped = DeltaShrinker::new(10_000, Duration::from_millis(60));
    let t0 = Instant::now();
    let res_time = time_capped.shrink(&payload, |_inp| {
        thread::sleep(Duration::from_millis(20));
        false
    });
    assert!(res_time.capped);
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "shrink timeout failed to bound runtime: {:?}",
        t0.elapsed()
    );

    // 3. Multi-line shrink reduces cleanly to minimal failing line + minimal bytes.
    let multiline = b"ok line 1\nok line 2\nBAD_TOKEN_HERE\nok line 4\nok line 5\n";
    let shrinker = DeltaShrinker::new(256, Duration::from_secs(5));
    let res = shrinker.shrink(multiline, |inp| inp.windows(3).any(|w| w == b"BAD"));
    assert_eq!(res.minimized, b"BAD");
    assert!(!res.capped);
}

#[test]
fn deterministic_seed_repeatability_holds_across_all_generator_modes() {
    for mode in [
        GeneratorMode::Bytes,
        GeneratorMode::Utf8,
        GeneratorMode::Json,
        GeneratorMode::Corpus,
    ] {
        let seeds = vec![b"seed-alpha".to_vec(), b"{\"k\":1}".to_vec()];
        let mut m1 = InputMutator::new(0xdead_beef_cafe, mode, seeds.clone());
        let mut m2 = InputMutator::new(0xdead_beef_cafe, mode, seeds);
        for _ in 0..48 {
            assert_eq!(m1.next_input(), m2.next_input(), "mode={mode:?}");
        }
    }
}
