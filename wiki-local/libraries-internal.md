# Bilanx — Internal Libraries & Embedded Core

> **Status:** Implemented & verified (`v0.1.0`). Every Rust source module strictly enforces `#![forbid(unsafe_code)]`, `<500` executable LOC, one primary domain type per file, no nesting `>50 LOC`, and zero external crates.

---

## 1. Internal Rust Modules (`src/`)

| Module | Primary Domain Type | Actual ExecLOC | Internal Deps | Single Responsibility |
| :--- | :--- | :---: | :--- | :--- |
| `src/lib.rs` | *(crate root)* | `14` | All internal modules | Declares `#![forbid(unsafe_code)]` and public library exports. |
| `src/main.rs` | *(binary entry)* | `6` | `cli` | Runs `bilanx` CLI and maps `ExitCode` (`0`/`1`/`2`). |
| `src/bin/bilanx-mcp.rs` | *(binary entry)* | `41` | `mcp`, `velum::mcp` | Runs `bilanx-mcp` stdio JSON-RPC 2.0 server with strict CLI flag matching (exit `2` on unknown/extra args). |
| `src/compare.rs` | `OutputComparator` | `423` | `velum::crypto`, `velum::json` | Implements `bytes`, `text-lf`, and `canonical-json` equivalence comparison on `(stdout, stderr_class, exit_code)` with non-UTF-8 binary-safe hex diff summaries. |
| `src/mutator.rs` | `InputMutator` | `396` | `velum::crypto`, `velum::json` | Pure-`std` `SplitMix64`/`xoshiro256**` PRNG generating and mutating raw bytes, UTF-8 edge cases, JSON payloads, and corpus seeds deterministically from `--seed` (`1..=i64::MAX`). |
| `src/shrinker.rs` | `DeltaShrinker` | `343` | `velum::crypto` | Bounded `ddmin` delta-debugging shrinker (empty probe, line pruning, byte chunks, byte simplification) with hard `max_steps`, `timeout`, and SHA-256 visited-set cycle caps. |
| `src/path_guard.rs` | `PathGuard` | `482` | `velum::root` | Enforces ancestor/leaf symlink & Windows `FILE_ATTRIBUTE_REPARSE_POINT` rejection, NTFS `.git`/`.sigillum`, ADS, and reserved DOS device rejection, `store_dir` validation, MCP `corpus_dir` confinement, and `promote --dest` containment. |
| `src/corpus.rs` | `RegressionCorpus` | `483` | `path_guard`, `velum::crypto`, `velum::json` | Manages externalized `reproducers/` and `receipts/` directories, SHA-256 deduplication, cross-process `StoreLock`, atomic writes with Windows retry, read-only `inspect`, symlink/reparse-safe replay & seed loading, and CLI-only `create_new` promotion to `tests/corpus/`. |
| `src/dual_runner.rs` | `DualBinaryRunner` | `487` | `adapters`, `compare`, `mutator`, `shrinker`, `corpus`, `receipt`, `velum::crypto`, `velum::os_tools` | Executes `--ref-cmd` and `--target-cmd` as argv arrays (no shell injection) via `velum::os_tools::run_with_deadline`, isolates ephemeral `{input}` scratch dirs in `Drop`, enforces store validation, zero-case/zero-budget/git-provenance fail-closed & checked campaign deadlines across shrinking, and replays within `wait_ms` (`write_receipt: false` for MCP). |
| `src/git_exec.rs` | `TrustedGit` | `431` | `velum::os_tools`, `velum::root` | Pure-`std`, `#![forbid(unsafe_code)]` trusted OS `git` resolver (fixed system paths, non-reparse/non-symlink, never `PATH` `.cmd`/`.bat`), cleared-env runner (`GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL=NUL`/`/dev/null`, `-c core.fsmonitor=false`), and pure-Rust Windows `core.autocrlf` preservation respecting local `.git/config` (incl. linked worktrees) before trusted `<GitInstallDir>/etc/gitconfig`. |
| `src/adapters/mod.rs` | `AdapterProbe` | `234` | `git_exec`, `velum::json`, `velum::os_tools` | Probes availability of `cargo-fuzz`, `proptest`, and trusted OS `git` (`TrustedGit`), maps 5-state `ToolLedgerState`, provides non-secret `base_env_allowlist`, and exports checked/clamped timeout helpers. |
| `src/adapters/proptest.rs` | `ProptestAdapter` | `349` | `adapters`, `corpus`, `receipt`, `velum::os_tools` | Runs workspace `proptest` suites out-of-process with deterministic `PROPTEST_SEED`, dash-filter refusal (`-- <filter>`), store validation, zero-timeout & git-provenance fail-closed, clamped timeouts, case-count parsing, and zero-case refusal. |
| `src/adapters/cargo_fuzz.rs` | `CargoFuzzAdapter` | `394` | `adapters`, `corpus`, `path_guard`, `receipt`, `velum::crypto`, `velum::os_tools` | Runs time-bounded (`--max-seconds`, `--max-runs`) offline `cargo fuzz run` with leading-`-` target guard, store validation, per-run `Drop`-cleaned artifact dirs, symlink-safe crash harvesting into `RegressionCorpus`, fails closed on zero budgets/runs or git provenance failure, and reports `NOT_INSTALLED` / `UNSUPPORTED_ENV` honestly. |
| `src/receipt.rs` | `DivergenceReceipt` | `446` | `adapters`, `corpus`, `git_exec`, `path_guard`, `velum::compact`, `velum::crypto`, `velum::json`, `velum::os_tools`, `velum::root` | Stamps `git_commit` and dirty/clean `git_tree` via `TrustedGit::run_in_repo` and isolated temp `GIT_INDEX_FILE` + `GIT_OBJECT_DIRECTORY` + `GIT_ALTERNATE_OBJECT_DIRECTORIES` + 19-dotdir ephemeral `core.excludesFile` under a 60 s overall deadline (zero `.git/objects/` mutation, removed in `Drop`), provides `provenance_failed` fail-closed check, shapes compact `<= 2048` B JSON, and lock-serializes symlink-safe Schema v1 receipt persistence. |
| `src/ready.rs` | `ReadyProbe` | `135` | `adapters`, `corpus`, `velum::compact`, `velum::health`, `velum::json`, `velum::root` | Resolves `project_root` (refusing `$HOME`/roots), validates `store_dir`, and emits read-only 5-state `HealthState` + 5-state `ToolLedgerState` readiness payload. |
| `src/cli.rs` | `CliRunner` | `469` | Domain modules, `velum::json` | Parses CLI flags (`--seed <= i64::MAX`, validated `--store-dir`) and dispatches `ready`, `run`, `replay`, `proptest`, `fuzz`, `promote` with compact shaping. |
| `src/mcp.rs` | `BilanxMcpHandler` | `472` | Domain modules, `path_guard`, `velum::json`, `velum::mcp`, `velum::root` | Strict-typed MCP handler exposing `bilanx_ready`, `bilanx_run`, zero-write `bilanx_replay`, and `bilanx_fuzz` (never exposing `promote`, rejecting caller `store_dir` on mutating tools, confining `corpus_dir` inside `project_root`). |

---

## 2. Embedded `Velum v0.3.5` Core Subset (`src/velum/`)

Bilanx embeds strictly the minimal transitive `super::*`-closed subset of `Velum/src/velum_core/` (**16 files total**):

| Embedded File | Purpose in Bilanx | Direct `super::*` Sibling Deps |
| :--- | :--- | :--- |
| `src/velum/mod.rs` | Valid subset module declarations (`#![allow(dead_code)]` + `pub mod <name>;` only). | Lists the 15 files below |
| `src/velum/crypto.rs` | FIPS 180-4 SHA-256 (`input_sha256`, shrinker visited-set hashing), hex codec, `id_bytes`/`id_hex`. | None |
| `src/velum/stamp.rs` | Canonical text/byte stamping for receipts. | `crypto.rs` |
| `src/velum/json.rs` | Strict RFC 8259 JSON model/serializer (`--compare canonical-json`, receipts, MCP). | `json_parse.rs` |
| `src/velum/json_parse.rs` | Strict RFC 8259 JSON parser (`MAX_NESTING_DEPTH = 128`). | `json.rs` |
| `src/velum/unicode.rs` | Invisible-character helpers required by `fence.rs`. | `crypto.rs`, `unicode_nfkc.rs` |
| `src/velum/unicode_nfkc.rs` | Pure-`std` NFKC subset normalization. | `unicode.rs`, `unicode_tables.rs` |
| `src/velum/unicode_tables.rs` | Compact Unicode 15.1.0 tables. | None |
| `src/velum/fence.rs` *(v0.3.4)* | JSON-safe `<stored-data>` (`stored_data`) prompt-injection fencing with automatic sentinel defanging (`<system>`, `<instructions>`, `<untrusted_source>`, `<tool_output>`) used by `mcp_dispatch.rs`. | `unicode.rs` |
| `src/velum/mcp.rs` *(v0.3.5)* | MCP protocol types, version negotiation, and `OVERSIZED_ID_PREFIX_BYTES` (`8 KiB`) oversized-line framing cap. | `json.rs`, `mcp_dispatch.rs` |
| `src/velum/mcp_dispatch.rs` *(v0.3.5)* | Newline-delimited JSON-RPC 2.0 stdio server (`MAX_LINE_BYTES = 4 MiB`, `catch_unwind`) retaining `8 KiB` prefix on oversized lines to echo primitive top-level `"id"` in `-32600` (`C2-CB-1`). | `fence.rs`, `json.rs`, `mcp.rs` |
| `src/velum/os_tools.rs` *(v0.3.5)* | 5-state `ToolLedgerState`, `probe_binary`, bounded-deadline `run_with_deadline` with pipe-drain and OS tree-kill cleanup delegating trusted tool lookup to `os_tools_resolve.rs`. | `json.rs`, `os_tools_resolve.rs` |
| `src/velum/os_tools_resolve.rs` *(v0.3.5)* | Pure-`std` `#![forbid(unsafe_code)]` trusted resolution for `ssh-keygen`, `git`, `taskkill.exe`, and suite siblings rejecting `.cmd`/`.bat`/`.com` wrappers (`C2-RT-12`). | `os_tools.rs` |
| `src/velum/root.rs` *(v0.3.4)* | Nearest `.git` root discovery, exported `is_windows_device_path`/`is_windows_drive_relative`/`is_os_system_root`, Windows NTFS/verbatim sanitization, CWD-relative/junction `$HOME`/root hard-refusal, unconditional Windows drive-relative, OS system-root, and `\\?\CON`/`CONIN$`/`CONOUT$`/`CLOCK$` refusal. | None |
| `src/velum/health.rs` *(v0.3.4)* | 5-state `HealthState` (`UNINDEXED..ERROR`) and `ReadyEnvelope`. | `json.rs` |
| `src/velum/compact.rs` *(v0.3.4)* | Proportional recursive compact `<= 2–4 KB` response shaper preserving nested summaries & metadata with `truncated_count` & `verbose_hint`. | `json.rs` |

### Cryptographic Verification
- `velum embed-check src/velum` passes (`OK (release=0.3.5 kind=subset files=16 stamp=8f7c6b9244b5cd34af49e9bf2d7918cd45f75a15e0ca6f70845e387f883c0756)`).
- `tests/velum_copy.rs` locks all 15 embedded leaf hashes in `cargo test --locked`.
