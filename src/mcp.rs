//! MCP JSON-RPC 2.0 tool registration and dispatch for `bilanx-mcp`.
//!
//! Security & convention invariants:
//! - Exposes strictly 4 tools: `bilanx_ready`, `bilanx_run`, `bilanx_replay`, `bilanx_fuzz`.
//! - NEVER exposes `promote` or mutates tracked repository files or `.git/index`.
//! - Enforces per-call `project_root` resolution with `$HOME`/filesystem-root refusal
//!   unless `allow_home_root: true` is passed explicitly.
//! - Compact-by-default JSON payloads (`<= 2048` bytes via `velum::compact`) with
//!   explicit `truncated_count` and `verbose_hint`; pass `verbose: true` for full output.

use std::path::{Path, PathBuf};

use crate::adapters::cargo_fuzz::{
    CargoFuzzAdapter, CargoFuzzConfig, DEFAULT_FUZZ_MAX_RUNS, DEFAULT_FUZZ_MAX_SECONDS,
};
use crate::compare::CompareMode;
use crate::corpus::RegressionCorpus;
use crate::dual_runner::{
    split_command_argv, DualBinaryRunner, DualRunConfig, ReplayConfig, DEFAULT_CASE_TIMEOUT_MS,
    DEFAULT_MAX_REPRODUCERS, DEFAULT_REPLAY_WAIT_MS,
};
use crate::mutator::{GeneratorMode, InputMutator};
use crate::path_guard::{PathGuard, PathGuardError};
use crate::ready::{resolve_project_root, ReadyProbe};
use crate::shrinker::{DEFAULT_MAX_SHRINK_STEPS, DEFAULT_SHRINK_TIMEOUT_MS};
use crate::velum::json::JsonValue;
use crate::velum::mcp::{
    ErrorClass, McpHandler, McpServerInfo, ToolAnnotations, ToolResult, ToolSpec,
};
use crate::velum::root::RootError;

const MAX_MCP_CASES: u64 = 100_000;
const MAX_MCP_SECONDS: u64 = 300;
const DEFAULT_MCP_RUN_MAX_SECONDS: u64 = 60;
const MAX_MCP_CASE_TIMEOUT_MS: u64 = 30_000;
const MAX_MCP_WAIT_MS: u64 = 60_000;
const MAX_MCP_SHRINK_STEPS: u64 = 5_000;
const MAX_MCP_SHRINK_TIMEOUT_MS: u64 = 30_000;
const MAX_MCP_FUZZ_RUNS: u64 = 1_000_000;

fn is_banned_mcp_executable_stem(stem: &str) -> bool {
    let low = stem.to_ascii_lowercase();
    let trimmed = low
        .strip_suffix(".exe")
        .or_else(|| low.strip_suffix(".cmd"))
        .or_else(|| low.strip_suffix(".bat"))
        .or_else(|| low.strip_suffix(".com"))
        .unwrap_or(&low);
    if trimmed.starts_with("python3.")
        || trimmed.starts_with("python2.")
        || trimmed.starts_with("perl5.")
        || trimmed.starts_with("ruby")
        || trimmed.starts_with("php")
        || trimmed.starts_with("lua")
        || trimmed.starts_with("bash")
        || trimmed.starts_with("zsh")
        || trimmed.starts_with("tclsh")
    {
        return true;
    }
    matches!(
        trimmed,
        "sh" | "bash"
            | "zsh"
            | "dash"
            | "ksh"
            | "csh"
            | "tcsh"
            | "fish"
            | "cmd"
            | "powershell"
            | "pwsh"
            | "python"
            | "python2"
            | "python3"
            | "node"
            | "deno"
            | "bun"
            | "ruby"
            | "perl"
            | "php"
            | "osascript"
            | "swift"
            | "awk"
            | "gawk"
            | "mawk"
            | "nawk"
            | "sed"
            | "gsed"
            | "find"
            | "tee"
            | "sqlite3"
            | "lua"
            | "tclsh"
            | "expect"
            | "env"
            | "sudo"
            | "su"
            | "xargs"
            | "script"
            | "arch"
            | "nice"
            | "nohup"
            | "caffeinate"
            | "xcrun"
            | "timeout"
            | "time"
            | "setsid"
            | "stdbuf"
            | "make"
            | "open"
            | "launchctl"
            | "plutil"
            | "sandbox-exec"
            | "rm"
            | "rmdir"
            | "mv"
            | "cp"
            | "dd"
            | "ln"
            | "unlink"
            | "chmod"
            | "chown"
            | "chflags"
            | "xattr"
            | "install"
            | "truncate"
            | "shred"
            | "ed"
            | "ex"
            | "vi"
            | "vim"
            | "patch"
            | "unzip"
            | "cpio"
            | "pax"
            | "bsdtar"
            | "curl"
            | "wget"
            | "ditto"
            | "tar"
            | "rsync"
            | "scp"
            | "nc"
            | "netcat"
            | "socat"
            | "git"
            | "ssh"
            | "ssh-keygen"
            | "sigillum"
            | "sigillum-mcp"
            | "legatus"
            | "legatus-mcp"
            | "mem-harness"
            | "adsertio"
            | "adsertio-mcp"
            | "fabrica"
            | "fabrica-mcp"
            | "praxis"
            | "praxis-mcp"
    )
}

fn resolve_command_on_path(bin: &str) -> Option<PathBuf> {
    let p = Path::new(bin);
    if p.components().count() > 1 {
        return p.exists().then(|| p.to_path_buf());
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let cand = dir.join(bin);
        if cand.is_file() {
            return Some(cand);
        }
        #[cfg(windows)]
        for ext in [".exe", ".cmd", ".bat", ".com"] {
            let with_ext = dir.join(format!("{bin}{ext}"));
            if with_ext.is_file() {
                return Some(with_ext);
            }
        }
    }
    None
}

fn extract_shebang_interpreters(path: &Path) -> Vec<String> {
    use std::io::Read;
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return Vec::new();
    };
    if !meta.file_type().is_file() {
        return Vec::new();
    }
    let Ok(mut f) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let mut buf = [0u8; 256];
    let n = f.read(&mut buf).unwrap_or(0);
    if n < 2 || &buf[..2] != b"#!" {
        return Vec::new();
    }
    let line_end = buf[..n]
        .iter()
        .position(|&b| b == b'\n' || b == b'\r')
        .unwrap_or(n);
    let line = String::from_utf8_lossy(&buf[2..line_end]);
    let parts: Vec<String> = line.split_whitespace().map(str::to_string).collect();
    if parts.is_empty() {
        return Vec::new();
    }
    let mut out = vec![parts[0].clone()];
    let first_stem = Path::new(&parts[0])
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if first_stem == "env" {
        for tok in parts.iter().skip(1) {
            if tok.starts_with('-') || tok.contains('=') {
                continue;
            }
            out.push(tok.clone());
            break;
        }
    }
    out
}

fn validate_mcp_command(label: &str, cmd: &[String]) -> Result<(), ToolResult> {
    let Some(bin) = cmd.first().filter(|s| !s.trim().is_empty()) else {
        return Err(ToolResult::err(
            ErrorClass::InvalidParams,
            format!("missing {label} executable"),
        ));
    };
    let check_single = |target_bin: &str, depth_note: &str| -> Result<PathBuf, ToolResult> {
        let p = Path::new(target_bin);
        if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
            if is_banned_mcp_executable_stem(name) {
                return Err(ToolResult::err(
                    ErrorClass::PolicyDenied,
                    format!("MCP {label} refuses {depth_note}shell, interpreter, or admin binary '{target_bin}'"),
                ));
            }
        }
        let resolved = resolve_command_on_path(target_bin).unwrap_or_else(|| p.to_path_buf());
        if let Ok(canon) = std::fs::canonicalize(&resolved) {
            if let Some(name) = canon.file_name().and_then(|s| s.to_str()) {
                if is_banned_mcp_executable_stem(name) {
                    return Err(ToolResult::err(
                        ErrorClass::PolicyDenied,
                        format!(
                            "MCP {label} refuses {depth_note}symlink/alias resolving to banned binary '{}'",
                            canon.display()
                        ),
                    ));
                }
            }
            return Ok(canon);
        }
        Ok(resolved)
    };
    let resolved = check_single(bin, "")?;
    for interp in extract_shebang_interpreters(&resolved) {
        let _ = check_single(&interp, "shebang script invoking ")?;
    }
    Ok(())
}

type ParsedRunArgs = (Option<PathBuf>, bool, Option<PathBuf>, bool, DualRunConfig);

/// Domain MCP handler backing the `bilanx-mcp` stdio JSON-RPC 2.0 server.
#[derive(Debug, Clone, Default)]
pub struct BilanxMcpHandler {
    default_store_dir: Option<PathBuf>,
}

impl BilanxMcpHandler {
    /// Creates a handler with standard externalized store resolution.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a handler with an explicit default store directory (useful for tests).
    pub fn with_store_dir(store_dir: PathBuf) -> Self {
        Self {
            default_store_dir: Some(store_dir),
        }
    }

    fn handle_ready(&self, args: &JsonValue) -> ToolResult {
        let (project_root, allow_home, store_dir, verbose) = match self.parse_common(args) {
            Ok(v) => v,
            Err(e) => return ToolResult::err(ErrorClass::InvalidParams, e),
        };
        match ReadyProbe.probe(project_root.as_deref(), allow_home, store_dir.as_deref()) {
            Ok(report) => ToolResult::ok(report.to_json_shaped(verbose).serialized),
            Err(err) => root_error_result(err),
        }
    }

    fn handle_run(&self, args: &JsonValue) -> ToolResult {
        if let Err(err) = reject_caller_store_dir(args, "bilanx_run") {
            return err;
        }
        let (project_root, allow_home, raw_corpus_dir, verbose, mut run_cfg) =
            match self.parse_run_args(args) {
                Ok(v) => v,
                Err(e) => return e,
            };
        let (root, store) = match self.resolve_root_and_store(
            project_root.as_deref(),
            allow_home,
            self.default_store_dir.as_deref(),
        ) {
            Ok(v) => v,
            Err(e) => return e,
        };
        run_cfg.corpus_dir = match raw_corpus_dir {
            Some(dir) => {
                match PathGuard::resolve_confined_existing_dir(&root, &dir, "corpus_dir") {
                    Ok(safe) => Some(safe),
                    Err(e) => return path_guard_error_result(e),
                }
            }
            None => None,
        };
        let receipt = DualBinaryRunner::new(root, RegressionCorpus::new(store)).run(&run_cfg);
        ToolResult::ok(receipt.to_json_shaped(verbose).serialized)
    }

    fn parse_run_args(&self, args: &JsonValue) -> Result<ParsedRunArgs, ToolResult> {
        let inv = |e: String| ToolResult::err(ErrorClass::InvalidParams, e);
        let (project_root, allow_home, _, verbose) = self.parse_common(args).map_err(inv)?;
        let ref_cmd = parse_cmd_arg(args, "ref_cmd").map_err(inv)?;
        let target_cmd = parse_cmd_arg(args, "target_cmd").map_err(inv)?;
        validate_mcp_command("ref_cmd", &ref_cmd)?;
        validate_mcp_command("target_cmd", &target_cmd)?;
        let compare =
            parse_opt_enum(args, "compare", CompareMode::parse, CompareMode::Bytes).map_err(inv)?;
        let generator = parse_opt_enum(
            args,
            "generator",
            GeneratorMode::parse,
            GeneratorMode::Bytes,
        )
        .map_err(inv)?;
        let cases = opt_u64_strict(args, "cases", 100).map_err(inv)?;
        if cases > MAX_MCP_CASES {
            return Err(inv(format!(
                "cases ({cases}) exceeds MCP maximum ({MAX_MCP_CASES})"
            )));
        }
        let seed = opt_opt_u64_strict(args, "seed")
            .map_err(inv)?
            .unwrap_or_else(InputMutator::generate_default_seed);
        let raw_corpus_dir = opt_path_strict(args, "corpus_dir").map_err(inv)?;
        let case_timeout_ms =
            opt_u64_strict(args, "case_timeout_ms", DEFAULT_CASE_TIMEOUT_MS).map_err(inv)?;
        if case_timeout_ms > MAX_MCP_CASE_TIMEOUT_MS {
            return Err(inv(format!(
                "case_timeout_ms ({case_timeout_ms}) exceeds MCP maximum ({MAX_MCP_CASE_TIMEOUT_MS})"
            )));
        }
        let max_seconds = match opt_opt_u64_strict(args, "max_seconds").map_err(inv)? {
            Some(s) if s > MAX_MCP_SECONDS => {
                return Err(inv(format!(
                    "max_seconds ({s}) exceeds MCP maximum ({MAX_MCP_SECONDS})"
                )));
            }
            Some(s) => Some(s),
            None => Some(DEFAULT_MCP_RUN_MAX_SECONDS),
        };
        let max_shrink_steps_u64 =
            opt_u64_strict(args, "max_shrink_steps", DEFAULT_MAX_SHRINK_STEPS as u64)
                .map_err(inv)?;
        if max_shrink_steps_u64 > MAX_MCP_SHRINK_STEPS {
            return Err(inv(format!(
                "max_shrink_steps ({max_shrink_steps_u64}) exceeds MCP maximum ({MAX_MCP_SHRINK_STEPS})"
            )));
        }
        let max_shrink_steps = max_shrink_steps_u64 as usize;
        let shrink_timeout_ms =
            opt_u64_strict(args, "shrink_timeout_ms", DEFAULT_SHRINK_TIMEOUT_MS).map_err(inv)?;
        if shrink_timeout_ms > MAX_MCP_SHRINK_TIMEOUT_MS {
            return Err(inv(format!(
                "shrink_timeout_ms ({shrink_timeout_ms}) exceeds MCP maximum ({MAX_MCP_SHRINK_TIMEOUT_MS})"
            )));
        }
        let cfg = DualRunConfig {
            ref_cmd,
            target_cmd,
            compare,
            generator,
            cases,
            seed,
            corpus_dir: None,
            case_timeout_ms,
            max_seconds,
            max_shrink_steps,
            shrink_timeout_ms,
            max_reproducers: DEFAULT_MAX_REPRODUCERS,
        };
        Ok((project_root, allow_home, raw_corpus_dir, verbose, cfg))
    }

    fn handle_replay(&self, args: &JsonValue) -> ToolResult {
        let (project_root, allow_home, store_opt, verbose) = match self.parse_common(args) {
            Ok(v) => v,
            Err(e) => return ToolResult::err(ErrorClass::InvalidParams, e),
        };
        let ref_cmd = match parse_cmd_arg(args, "ref_cmd") {
            Ok(v) => v,
            Err(e) => return ToolResult::err(ErrorClass::InvalidParams, e),
        };
        let target_cmd = match parse_cmd_arg(args, "target_cmd") {
            Ok(v) => v,
            Err(e) => return ToolResult::err(ErrorClass::InvalidParams, e),
        };
        if let Err(err) = validate_mcp_command("ref_cmd", &ref_cmd) {
            return err;
        }
        if let Err(err) = validate_mcp_command("target_cmd", &target_cmd) {
            return err;
        }
        let compare = match parse_opt_enum(args, "compare", CompareMode::parse, CompareMode::Bytes)
        {
            Ok(m) => m,
            Err(e) => return ToolResult::err(ErrorClass::InvalidParams, e),
        };
        let wait_ms = match opt_u64_strict(args, "wait_ms", DEFAULT_REPLAY_WAIT_MS) {
            Ok(v) if v <= MAX_MCP_WAIT_MS => v,
            Ok(v) => {
                return ToolResult::err(
                    ErrorClass::InvalidParams,
                    format!("wait_ms ({v}) exceeds MCP maximum ({MAX_MCP_WAIT_MS})"),
                )
            }
            Err(e) => return ToolResult::err(ErrorClass::InvalidParams, e),
        };
        let case_timeout_ms = match opt_u64_strict(args, "case_timeout_ms", DEFAULT_CASE_TIMEOUT_MS)
        {
            Ok(v) if v <= MAX_MCP_CASE_TIMEOUT_MS => v,
            Ok(v) => {
                return ToolResult::err(
                    ErrorClass::InvalidParams,
                    format!(
                        "case_timeout_ms ({v}) exceeds MCP maximum ({MAX_MCP_CASE_TIMEOUT_MS})"
                    ),
                )
            }
            Err(e) => return ToolResult::err(ErrorClass::InvalidParams, e),
        };

        let (root, store) = match self.resolve_root_and_store(
            project_root.as_deref(),
            allow_home,
            store_opt.as_deref(),
        ) {
            Ok(v) => v,
            Err(e) => return e,
        };
        let runner = DualBinaryRunner::new(root, RegressionCorpus::new(store));

        // MCP `bilanx_replay` advertises `read_only_hint: true` -> never writes disk.
        let receipt = runner.replay(&ReplayConfig {
            ref_cmd,
            target_cmd,
            compare,
            wait_ms,
            case_timeout_ms,
            write_receipt: false,
        });
        ToolResult::ok(receipt.to_json_shaped(verbose).serialized)
    }

    fn handle_fuzz(&self, args: &JsonValue) -> ToolResult {
        if let Err(err) = reject_caller_store_dir(args, "bilanx_fuzz") {
            return err;
        }
        let (project_root, allow_home, _, verbose) = match self.parse_common(args) {
            Ok(v) => v,
            Err(e) => return ToolResult::err(ErrorClass::InvalidParams, e),
        };
        let target = match opt_str_strict(args, "target") {
            Ok(Some(t)) => t,
            Ok(None) => {
                return ToolResult::err(
                    ErrorClass::InvalidParams,
                    "missing required field 'target'",
                )
            }
            Err(e) => return ToolResult::err(ErrorClass::InvalidParams, e),
        };
        let max_seconds = match opt_u64_strict(args, "max_seconds", DEFAULT_FUZZ_MAX_SECONDS) {
            Ok(v) if v <= MAX_MCP_SECONDS => v,
            Ok(v) => {
                return ToolResult::err(
                    ErrorClass::InvalidParams,
                    format!("max_seconds ({v}) exceeds MCP maximum ({MAX_MCP_SECONDS})"),
                )
            }
            Err(e) => return ToolResult::err(ErrorClass::InvalidParams, e),
        };
        let max_runs = match opt_u64_strict(args, "max_runs", DEFAULT_FUZZ_MAX_RUNS) {
            Ok(v) if v <= MAX_MCP_FUZZ_RUNS => v,
            Ok(v) => {
                return ToolResult::err(
                    ErrorClass::InvalidParams,
                    format!("max_runs ({v}) exceeds MCP maximum ({MAX_MCP_FUZZ_RUNS})"),
                )
            }
            Err(e) => return ToolResult::err(ErrorClass::InvalidParams, e),
        };

        let (root, store) = match self.resolve_root_and_store(
            project_root.as_deref(),
            allow_home,
            self.default_store_dir.as_deref(),
        ) {
            Ok(v) => v,
            Err(e) => return e,
        };
        let corpus = RegressionCorpus::new(store);
        let receipt = CargoFuzzAdapter.run(
            &CargoFuzzConfig {
                project_root: root,
                target: target.to_string(),
                max_seconds,
                max_runs,
                cargo_bin: None,
            },
            &corpus,
        );
        ToolResult::ok(receipt.to_json_shaped(verbose).serialized)
    }

    fn resolve_root_and_store(
        &self,
        project_root: Option<&std::path::Path>,
        allow_home: bool,
        store_opt: Option<&std::path::Path>,
    ) -> Result<(PathBuf, PathBuf), ToolResult> {
        let root = resolve_project_root(project_root, allow_home).map_err(root_error_result)?;
        let store = RegressionCorpus::resolve_store_dir_checked(&root, store_opt)
            .map_err(path_guard_error_result)?;
        Ok((root, store))
    }

    fn parse_common(
        &self,
        args: &JsonValue,
    ) -> Result<(Option<PathBuf>, bool, Option<PathBuf>, bool), String> {
        let project_root = opt_path_strict(args, "project_root")?;
        let allow_home = opt_bool_strict(args, "allow_home_root", false)?;
        let store_dir =
            opt_path_strict(args, "store_dir")?.or_else(|| self.default_store_dir.clone());
        let verbose = opt_bool_strict(args, "verbose", false)?;
        Ok((project_root, allow_home, store_dir, verbose))
    }
}

impl McpHandler for BilanxMcpHandler {
    fn server_info(&self) -> McpServerInfo {
        McpServerInfo {
            name: "bilanx".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            instructions: "Differential equivalence runner, bounded delta shrinker, and property/fuzz oracle. Pass project_root per call; $HOME and filesystem roots are refused unless allow_home_root: true.".to_string(),
        }
    }

    fn tools(&self) -> Vec<ToolSpec> {
        vec![
            ToolSpec {
                name: "bilanx_ready".to_string(),
                description: "Probe externalized corpus HealthState (5-state) and runner tool_ledger (5-state) without writing disk.".to_string(),
                input_schema: schema_obj(
                    vec![
                        ("project_root", str_prop("Target repository root path")),
                        ("allow_home_root", bool_prop("Explicitly permit $HOME or filesystem root")),
                        ("store_dir", str_prop("Optional externalized store directory override")),
                        ("verbose", bool_prop("Return full untruncated payload")),
                    ],
                    &[],
                ),
                annotations: ToolAnnotations {
                    title: "Bilanx Ready".to_string(),
                    read_only_hint: true,
                    destructive_hint: false,
                    idempotent_hint: true,
                    open_world_hint: false,
                },
            },
            ToolSpec {
                name: "bilanx_run".to_string(),
                description: "Run a bounded dual-binary differential campaign (--ref-cmd vs --target-cmd) and shrink any divergence to a minimal reproducer.".to_string(),
                input_schema: schema_obj(
                    vec![
                        ("ref_cmd", str_prop("Reference command string or argv string array")),
                        ("target_cmd", str_prop("Target command string or argv string array")),
                        ("compare", str_prop("bytes | text-lf | canonical-json")),
                        ("generator", str_prop("bytes | utf8 | json | corpus")),
                        ("cases", int_prop("Number of differential test cases (>= 1)")),
                        ("seed", int_prop("Deterministic 64-bit PRNG seed")),
                        ("case_timeout_ms", int_prop("Per-case timeout in milliseconds")),
                        ("max_seconds", int_prop("Optional overall campaign time cap in seconds")),
                        ("max_shrink_steps", int_prop("Maximum delta-debugging shrink evaluations")),
                        ("project_root", str_prop("Target repository root path")),
                        ("allow_home_root", bool_prop("Explicitly permit $HOME or filesystem root")),
                        ("verbose", bool_prop("Return full untruncated payload")),
                    ],
                    &["ref_cmd", "target_cmd"],
                ),
                annotations: ToolAnnotations {
                    title: "Bilanx Differential Run".to_string(),
                    read_only_hint: false,
                    destructive_hint: false,
                    idempotent_hint: false,
                    open_world_hint: false,
                },
            },
            ToolSpec {
                name: "bilanx_replay".to_string(),
                description: "Replay all persisted regression corpus reproducers against the current compiled binary within wait_ms.".to_string(),
                input_schema: schema_obj(
                    vec![
                        ("ref_cmd", str_prop("Reference command string or argv string array")),
                        ("target_cmd", str_prop("Target command string or argv string array")),
                        ("compare", str_prop("bytes | text-lf | canonical-json")),
                        ("wait_ms", int_prop("Overall replay deadline in milliseconds (default 5000)")),
                        ("case_timeout_ms", int_prop("Per-reproducer timeout in milliseconds")),
                        ("project_root", str_prop("Target repository root path")),
                        ("allow_home_root", bool_prop("Explicitly permit $HOME or filesystem root")),
                        ("verbose", bool_prop("Return full untruncated payload")),
                    ],
                    &["ref_cmd", "target_cmd"],
                ),
                annotations: ToolAnnotations {
                    title: "Bilanx Corpus Replay".to_string(),
                    read_only_hint: true,
                    destructive_hint: false,
                    idempotent_hint: true,
                    open_world_hint: false,
                },
            },
            ToolSpec {
                name: "bilanx_fuzz".to_string(),
                description: "Run an offline, time-bounded cargo-fuzz campaign and harvest crashes into the externalized corpus.".to_string(),
                input_schema: schema_obj(
                    vec![
                        ("target", str_prop("Fuzz target name")),
                        ("max_seconds", int_prop("Time budget in seconds (default 30)")),
                        ("max_runs", int_prop("Maximum fuzz runs (default 10000)")),
                        ("project_root", str_prop("Target repository root path")),
                        ("allow_home_root", bool_prop("Explicitly permit $HOME or filesystem root")),
                        ("verbose", bool_prop("Return full untruncated payload")),
                    ],
                    &["target"],
                ),
                annotations: ToolAnnotations {
                    title: "Bilanx Offline Fuzz".to_string(),
                    read_only_hint: false,
                    destructive_hint: false,
                    idempotent_hint: false,
                    open_world_hint: false,
                },
            },
        ]
    }

    fn call_tool(&self, name: &str, args: &JsonValue) -> ToolResult {
        match name {
            "bilanx_ready" => self.handle_ready(args),
            "bilanx_run" => self.handle_run(args),
            "bilanx_replay" => self.handle_replay(args),
            "bilanx_fuzz" => self.handle_fuzz(args),
            _ => ToolResult::err(ErrorClass::NotFound, format!("unknown tool '{name}'")),
        }
    }
}

fn parse_cmd_arg(args: &JsonValue, key: &str) -> Result<Vec<String>, String> {
    let Some(val) = args.get(key) else {
        return Err(format!("missing required field '{key}'"));
    };
    if let Some(s) = val.as_str() {
        return split_command_argv(s);
    }
    if let Some(arr) = val.as_array() {
        let mut out = Vec::with_capacity(arr.len());
        for item in arr {
            let Some(s) = item.as_str() else {
                return Err(format!("field '{key}' array elements must be strings"));
            };
            if s.contains('\0') {
                return Err(format!("field '{key}' contains NUL byte"));
            }
            out.push(s.to_string());
        }
        if out.is_empty() || out[0].is_empty() {
            return Err(format!("field '{key}' must not be empty"));
        }
        return Ok(out);
    }
    Err(format!(
        "field '{key}' must be a command string or string array"
    ))
}

fn opt_str_strict<'a>(args: &'a JsonValue, key: &str) -> Result<Option<&'a str>, String> {
    match args.get(key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(JsonValue::Str(s)) => {
            if s.trim().is_empty() {
                Err(format!("field '{key}' must not be blank"))
            } else {
                Ok(Some(s.as_str()))
            }
        }
        Some(_) => Err(format!("field '{key}' must be a string")),
    }
}

fn opt_path_strict(args: &JsonValue, key: &str) -> Result<Option<PathBuf>, String> {
    Ok(opt_str_strict(args, key)?.map(PathBuf::from))
}

fn opt_bool_strict(args: &JsonValue, key: &str, default: bool) -> Result<bool, String> {
    match args.get(key) {
        None | Some(JsonValue::Null) => Ok(default),
        Some(JsonValue::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("field '{key}' must be a boolean")),
    }
}

fn opt_opt_u64_strict(args: &JsonValue, key: &str) -> Result<Option<u64>, String> {
    match args.get(key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(JsonValue::Int(n)) if *n >= 0 => Ok(Some(*n as u64)),
        Some(_) => Err(format!("field '{key}' must be a non-negative integer")),
    }
}

fn opt_u64_strict(args: &JsonValue, key: &str, default: u64) -> Result<u64, String> {
    Ok(opt_opt_u64_strict(args, key)?.unwrap_or(default))
}

fn parse_opt_enum<T>(
    args: &JsonValue,
    key: &str,
    parser: fn(&str) -> Result<T, String>,
    default: T,
) -> Result<T, String> {
    match opt_str_strict(args, key)? {
        Some(s) => parser(s),
        None => Ok(default),
    }
}

fn reject_caller_store_dir(args: &JsonValue, tool: &str) -> Result<(), ToolResult> {
    match args.get("store_dir") {
        None | Some(JsonValue::Null) => Ok(()),
        Some(_) => Err(ToolResult::err(
            ErrorClass::PolicyDenied,
            format!("caller-supplied 'store_dir' is not permitted on mutating MCP tool '{tool}'"),
        )),
    }
}

fn path_guard_error_result(err: PathGuardError) -> ToolResult {
    let class = match err {
        PathGuardError::PolicyDenied(_) => ErrorClass::PolicyDenied,
        PathGuardError::Invalid(_) => ErrorClass::InvalidParams,
    };
    ToolResult::err(class, err.to_string())
}

fn root_error_result(err: RootError) -> ToolResult {
    let class = match err {
        RootError::HomeDirRefused(_)
        | RootError::FilesystemRootRefused(_)
        | RootError::UnsafePath(_) => ErrorClass::PolicyDenied,
        _ => ErrorClass::InvalidParams,
    };
    ToolResult::err(class, err.to_string())
}

fn str_prop(desc: &str) -> JsonValue {
    JsonValue::object(vec![
        ("type", JsonValue::Str("string".to_string())),
        ("description", JsonValue::Str(desc.to_string())),
    ])
}

fn bool_prop(desc: &str) -> JsonValue {
    JsonValue::object(vec![
        ("type", JsonValue::Str("boolean".to_string())),
        ("description", JsonValue::Str(desc.to_string())),
    ])
}

fn int_prop(desc: &str) -> JsonValue {
    JsonValue::object(vec![
        ("type", JsonValue::Str("integer".to_string())),
        ("description", JsonValue::Str(desc.to_string())),
    ])
}

fn schema_obj(props: Vec<(&str, JsonValue)>, required: &[&str]) -> JsonValue {
    let req: Vec<JsonValue> = required
        .iter()
        .map(|s| JsonValue::Str((*s).to_string()))
        .collect();
    JsonValue::object(vec![
        ("type", JsonValue::Str("object".to_string())),
        ("properties", JsonValue::object(props)),
        ("required", JsonValue::Array(req)),
    ])
}
