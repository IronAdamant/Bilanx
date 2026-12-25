# Bilanx — External Adapters, Provenance Receipts & CLI/MCP Servers

First-principles engineering reference for `adapters/`, `receipt.rs`, `ready.rs`, `cli.rs`, and `mcp.rs`.

---

## 1. `src/git_exec.rs` — `TrustedGit`

- **First-Principles Motivation (`C1-RT-4`, `C2-E2E-1`):** Invoking bare `"git"` via `PATH` or inheriting caller `GIT_*` environment variables exposes provenance stamping and readiness probes to `PATH` `git.cmd`/`.bat` spoofing and `GIT_CONFIG_COUNT` -> `core.fsmonitor` arbitrary command execution. `TrustedGit` resolves the OS `git` binary strictly from fixed trusted system locations (non-reparse/non-symlink `Program Files\Git\...` on Windows, root-owned non-writable `/usr/bin/git`.. on Unix), runs under `velum::os_tools::run_with_deadline` (`Command::env_clear()`, scrubbing every `GIT_*` case-insensitively), pins `PATH` to trusted OS directories, sets `GIT_CONFIG_NOSYSTEM=1` and `GIT_CONFIG_GLOBAL=NUL`/`/dev/null`, and prepends `-c core.fsmonitor=false`. Because `GIT_CONFIG_NOSYSTEM=1` suppresses Git for Windows' `core.autocrlf = true` system default, `TrustedGit::run_in_repo` inspects the repository's local `.git/config` (resolving linked worktree `.git` file `gitdir:` + `commondir` and `config.worktree`) first; if unset locally on Windows, it reads ONLY the non-executable `[core] autocrlf` (`true`/`false`/`input`) value in pure Rust from trusted `<GitInstallDir>/etc/gitconfig` (walking up from trusted `git.exe`, refusing symlinks and NTFS reparse points on every component) and passes `-c core.autocrlf=<val>` alongside `-c core.fsmonitor=false`.
- **Key APIs:** `TrustedGit::system_git`, `TrustedGit::probe`, `TrustedGit::run`, `TrustedGit::run_in_repo`, `TrustedGit::parse_core_autocrlf`, `TrustedGit::local_repo_sets_autocrlf`, `TrustedGit::system_autocrlf_from_git_bin`.

---

## 2. `src/adapters/mod.rs` — `AdapterProbe`

- **First-Principles Motivation:** Optional external tools must never be silently auto-installed and must never report false-green `PASS` when absent or unsupported. `AdapterProbe` maps Velum's 5-state `ToolLedgerState` into canonical uppercase wire tokens (`PASS | FAIL | NOT_INSTALLED | UNSUPPORTED_ENV | NOT_RUN`) and provides a curated non-secret `base_env_allowlist()` for `velum::os_tools::run_with_deadline`.
- **Key APIs:** `LedgerItem::to_json`, `AdapterProbe::probe_git`, `probe_proptest`, `probe_cargo_fuzz`, `probe_all`.

---

## 2. `src/adapters/proptest.rs` — `ProptestAdapter`

- **Behavior:** Drives workspace `cargo test --manifest-path <root>/Cargo.toml [--offline] [filter] -- --nocapture` out-of-process with `PROPTEST_SEED` / `BILANX_PROPTEST_SEED` propagation and bounded `--timeout-secs`. Parses both `libtest` counts (`N passed; M failed`) and explicit `proptest: executed K cases` lines, harvests `minimal failing input:` lines into `RegressionCorpus`, and enforces unconditional fail-closed `cases_executed == 0 -> FAIL`.
- **Key APIs:** `ProptestAdapter::run`, `parse_proptest_counts`.

---

## 3. `src/adapters/cargo_fuzz.rs` — `CargoFuzzAdapter`

- **Behavior:** Probes `cargo fuzz --version` first to distinguish `NOT_INSTALLED` from `UNSUPPORTED_ENV` (e.g., missing nightly/sanitizer or unsupported Windows host). Runs strictly offline (`CARGO_NET_OFFLINE=true`) and bounded (`-max_total_time`, `-runs`, externalized `-artifact_prefix=<store>/fuzz-artifacts/<target>/`), parses LibFuzzer run counts (`Done N runs` / `#N`), harvests crash/timeout/oom artifacts into `RegressionCorpus` with exact `input_sha256`, and fails closed on `0` executed runs.
- **Key APIs:** `CargoFuzzAdapter::run`, `parse_libfuzzer_runs`.

---

## 4. `src/receipt.rs` — `DivergenceReceipt`

- **Zero `.git/index` & `.git/objects/` Mutation Invariant:** `stamp_git_provenance` (60 s overall deadline via `DEFAULT_GIT_PROVENANCE_TIMEOUT_MS = 60_000` / `stamp_git_provenance_with_timeout`) resolves `<git_dir>` and `<git_common_dir>`, copies `<git_dir>/index` into a private OS temp directory (`TempGitIndex` cleaned unconditionally in `Drop`), points `GIT_OBJECT_DIRECTORY` at an ephemeral temp object store with `GIT_ALTERNATE_OBJECT_DIRECTORIES` reading real objects read-only, excludes all 19 shared suite tool-state dotdirs (`.adsertio`, `.atlas`, `.bilanx`, `.certum`, `.chisel`, `.coordinationhub`, `.fabrica`, `.legatus`, `.libellus`, `.limes`, `.mem-harness`, `.praxis`, `.probatio`, `.relatum`, `.sigillum`, `.stele-context`, `.trammel`, `.vigil`, `.wikifier`) from untracked staging via ephemeral `core.excludesFile` (so clean repos with sibling tool stores always emit `HEAD^{tree}` without colliding with `.git/info/exclude`), and runs `write-tree`. If a git repository fails to produce `git_tree` (timeout, git failure, or missing `git`), `DivergenceReceipt::provenance_failed` and `is_pass()` fail closed (`status: "fail"`, exit `1`) while non-git directories still emit `NOT_RUN` and pass.
- **Compact Shaping & Persistence:** `to_json_shaped(false)` enforces `<= 2048` bytes via `velum::compact::shape_json_items` with exact `truncated_count` and `verbose_hint`, while `write_to_store` validates `store_dir` and rejects symlinks/reparse points before persisting full Schema v1 JSON to `<store>/receipts/latest.json` and `<store>/receipts/<mode>-latest.json` for `Adsertio` (`bilanx:`).

---

## 5. `src/ready.rs` — `ReadyProbe`

- **Per-Call Root & Store Guard:** `resolve_project_root` wraps `velum::root::discover_git_root` and `validate_root_path`, resolving linked worktrees and Windows `\\?\` paths while hard-refusing `$HOME`, filesystem roots (`C:\`, `/`), Windows devices, and NTFS ADS unless `allow_home_root: true` is passed; `ReadyProbe::probe` also validates `store_dir` via `RegressionCorpus::resolve_store_dir_checked`.
- **5-State Health vs. Ledger Separation:** Emits `velum::health::HealthState` (`READY_EMPTY` when 0 reproducers, `READY` when >= 1, `ERROR` on store corruption) separately from `tool_ledger[]` without writing to disk.

---

## 6. `src/cli.rs` (`CliRunner`) & `src/mcp.rs` (`BilanxMcpHandler`)

- **`bilanx` CLI (`src/main.rs` -> `src/cli.rs`):** Supports `ready`, `run`, `replay`, `proptest`, `fuzz`, and CLI-only `promote` with validated `--store-dir` and exit codes `0` (pass/ready/help), `1` (divergence/0-cases/timeout/provenance-fail/refused/not-installed), and `2` (usage error).
- **`bilanx-mcp` MCP Server (`src/bin/bilanx-mcp.rs` -> `src/mcp.rs`):** Strictly validates CLI args (`[]`, `["--read-only"]`, `["-h"|"--help"]`, `["-V"|"--version"]`, exiting `2` on unknown/extra args before entering `serve_stdio`). Implements `velum::mcp::McpHandler` over newline-delimited JSON-RPC 2.0 (`MAX_LINE_BYTES = 4 MiB`, `catch_unwind` isolation, `--read-only` mode). Exposes strictly 4 tools (`bilanx_ready`, `bilanx_run`, zero-write `bilanx_replay`, `bilanx_fuzz`), never exposes working-tree `promote`, refuses caller-supplied `store_dir` on mutating tools (`bilanx_run`, `bilanx_fuzz`), and confines MCP `corpus_dir` strictly inside `project_root`.
