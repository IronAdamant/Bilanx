# Bilanx — Complete Project Documentation

> First-line invariant: **Read this file before any code change.** Bilanx is a pure-`std`, zero-external-dependency Rust differential equivalence runner, bounded delta-debugging shrinker, and property/fuzz oracle (Backend `#17`). Every Rust source file MUST stay strictly `<500` executable LOC, define at most one primary domain type, contain zero unresolved TODOs, and enforce `#![forbid(unsafe_code)]`.

Updated: 2026-12-25 (`v0.2.10` — Meta-Adversarial Review #2 Remediation: `MR2-S-7` 19 shared suite tool-state dotdir `core.excludesFile` exclusions in ephemeral `git_tree` stamping).

## Repository Documentation Policy

- **Root directory:** Strictly `README.md`, `COMPLETE_PROJECT_DOCUMENTATION.md`, and `LLM_Development.md` (no stray `.md` or `.txt` files at root; any future auxiliary notes go under `Text Files/`).
- **Wiki directory (`wiki-local/`):** Markdown only. Update relevant wiki pages, `wiki-local/versions/`, and this file on every file add, rename, or removal.

---

## Documentation & Wiki Files

| Path | Purpose | Deps | Wiki Link |
| :--- | :--- | :--- | :--- |
| `README.md` | Non-technical plain-English overview, everyday usage guide, and quickstart. | None | [index.md](wiki-local/index.md) |
| `AGENTS.md` | Deep technical reference and agent contract (hard invariants, CLI/MCP specs, exit codes, shrinker & corpus rules, suite integration). | None | [spec-project.md](wiki-local/spec-project.md) |
| `CHANGELOG.md` | Release changelog summarizing v0.1.0 features, Velum v0.3.6 alignment, and adversarial QA hardening. | None | [v0.2.10.md](wiki-local/versions/v0.2.10.md) |
| `COMPLETE_PROJECT_DOCUMENTATION.md` | Master file inventory and modularity contract (`<500` LOC, 1 primary type per file). | None | [index.md](wiki-local/index.md) |
| `LLM_Development.md` | Append-only chronological development log and phase table. | None | [v0.2.0.md](wiki-local/versions/v0.2.0.md) |
| `wiki-local/spec-project.md` | Phase 0.0 engineering spec: dual-binary differential modes, PRNG mutator, bounded shrinker, `proptest`/`cargo-fuzz` adapters, CLI/MCP contracts, JSON schemas, acceptance criteria. | None | [spec-project.md](wiki-local/spec-project.md) |
| `wiki-local/index.md` | Mermaid `flowchart TD` architecture tree and wiki navigation hub. | None | [index.md](wiki-local/index.md) |
| `wiki-local/glossary.md` | First-principles glossary of differential testing, shrinking, fuzzing, and suite terms. | None | [glossary.md](wiki-local/glossary.md) |
| `wiki-local/libraries-internal.md` | `<500` LOC internal module inventory and embedded `Velum v0.3.5` core subset. | None | [libraries-internal.md](wiki-local/libraries-internal.md) |
| `wiki-local/libraries-external.md` | Zero external Rust crate policy + presence-gated out-of-process adapters (`cargo-fuzz`, `cargo test` for `proptest`, `git`). | None | [libraries-external.md](wiki-local/libraries-external.md) |
| `wiki-local/funcs-runner.md` | First-principles reference for `compare`, `mutator`, `shrinker`, `corpus`, and `dual_runner`. | None | [funcs-runner.md](wiki-local/funcs-runner.md) |
| `wiki-local/funcs-adapters-and-servers.md` | First-principles reference for `adapters/`, `receipt`, `ready`, `cli`, and `mcp`. | None | [funcs-adapters-and-servers.md](wiki-local/funcs-adapters-and-servers.md) |
| `wiki-local/todo-wiki.md` | Phased implementation and verification checklist. | None | [todo-wiki.md](wiki-local/todo-wiki.md) |
| `wiki-local/versions/v0.1.0.md` | Initial Phase 0.0 specification log. | None | [v0.1.0.md](wiki-local/versions/v0.1.0.md) |
| `wiki-local/versions/v0.2.0.md` | Phases 1–3 standalone implementation & verification log. | None | [v0.2.0.md](wiki-local/versions/v0.2.0.md) |
| `wiki-local/versions/v0.2.1.md` | Pass #1 Adversarial QA remediation log (`B1–B5`). | None | [v0.2.1.md](wiki-local/versions/v0.2.1.md) |
| `wiki-local/versions/v0.2.2.md` | Embedded `Velum v0.3.1` core subset sync log. | None | [v0.2.2.md](wiki-local/versions/v0.2.2.md) |
| `wiki-local/versions/v0.2.3.md` | Embedded `Velum v0.3.2` core subset sync log. | None | [v0.2.3.md](wiki-local/versions/v0.2.3.md) |
| `wiki-local/versions/v0.2.4.md` | Pass #2 Adversarial QA remediation log (`B-P2-1`..`B-P2-5`). | None | [v0.2.4.md](wiki-local/versions/v0.2.4.md) |
| `wiki-local/versions/v0.2.5.md` | Embedded `Velum v0.3.3` core subset sync log. | None | [v0.2.5.md](wiki-local/versions/v0.2.5.md) |
| `wiki-local/versions/v0.2.6.md` | Combined Suite #1 `C1-RT-4` trusted OS `git` & `GIT_*`/`fsmonitor` scrubbing log. | None | [v0.2.6.md](wiki-local/versions/v0.2.6.md) |
| `wiki-local/versions/v0.2.7.md` | Embedded `Velum v0.3.4` core subset sync log. | None | [v0.2.7.md](wiki-local/versions/v0.2.7.md) |
| `wiki-local/versions/v0.2.8.md` | Combined Suite #2 `C2-E2E-1` pure-Rust Windows `core.autocrlf` preservation log. | None | [v0.2.8.md](wiki-local/versions/v0.2.8.md) |
| `wiki-local/versions/v0.2.9.md` | Embedded `Velum v0.3.5` core subset sync log (`mcp.rs`, `mcp_dispatch.rs`, `os_tools.rs`, `os_tools_resolve.rs`). | None | [v0.2.9.md](wiki-local/versions/v0.2.9.md) |
| `wiki-local/versions/v0.2.10.md` | Meta-Adversarial Review #2 hardening log (`MR2-S-7` 19 shared suite tool-state dotdir exclusions in ephemeral `git_tree` stamping). | None | [v0.2.10.md](wiki-local/versions/v0.2.10.md) |

---

## Workspace Root & Build Files

| Path | Purpose | Deps | Wiki Link |
| :--- | :--- | :--- | :--- |
| `Cargo.toml` | Single-crate package `bilanx` (`edition = "2021"`, empty dep tables, binaries `bilanx` and `bilanx-mcp`). | `std` only | [libraries-external.md](wiki-local/libraries-external.md) |
| `Cargo.lock` | Locked manifest containing strictly `1` package (`bilanx`). | `Cargo.toml` | [libraries-external.md](wiki-local/libraries-external.md) |
| `rust-toolchain.toml` | Pins Rust `1.83.0` toolchain. | None | [spec-project.md](wiki-local/spec-project.md) |
| `.github/workflows/ci.yml` | 3-OS (`ubuntu-latest`, `macos-latest`, `windows-latest`) GitHub Actions CI running `fmt`, `clippy -D warnings`, `test --locked`, and `build --release --locked` on Rust `1.83.0`. | None | [spec-project.md](wiki-local/spec-project.md) |
| `.gitignore` | Ignores `/target/`, `/.bilanx/`, and scratch artifacts. | None | [spec-project.md](wiki-local/spec-project.md) |
| `LICENSE` | MIT licence text. | None | [spec-project.md](wiki-local/spec-project.md) |

---

## Rust Source Modules (`src/`, Strictly `<500` ExecLOC & 1 Primary Type Per File)

| Path | Purpose | Deps | Wiki Link |
| :--- | :--- | :--- | :--- |
| `src/lib.rs` | Crate root enforcing `#![forbid(unsafe_code)]` and exporting domain modules (14 exec LOC). | `std`, internal modules | [libraries-internal.md](wiki-local/libraries-internal.md) |
| `src/main.rs` | Thin entrypoint for the `bilanx` CLI binary (6 exec LOC). | `std`, `cli` | [funcs-adapters-and-servers.md](wiki-local/funcs-adapters-and-servers.md) |
| `src/bin/bilanx-mcp.rs` | Thin entrypoint for the `bilanx-mcp` stdio JSON-RPC 2.0 MCP server with strict CLI flag matching (exit `2` on unknown/extra args) (41 exec LOC). | `std`, `mcp`, `velum::mcp` | [funcs-adapters-and-servers.md](wiki-local/funcs-adapters-and-servers.md) |
| `src/compare.rs` | `OutputComparator` — compares stdout, stderr class, and exit code under `bytes \| text-lf \| canonical-json` with non-UTF-8 binary-safe diff summaries (423 exec LOC). | `std`, `velum::crypto`, `velum::json` | [funcs-runner.md](wiki-local/funcs-runner.md) |
| `src/mutator.rs` | `InputMutator` — pure-`std` deterministic `SplitMix64`/`xoshiro256**` PRNG + byte, UTF-8, JSON, and corpus generator/mutator with lossless `1..=i64::MAX` default seed (396 exec LOC). | `std`, `velum::crypto`, `velum::json` | [funcs-runner.md](wiki-local/funcs-runner.md) |
| `src/shrinker.rs` | `DeltaShrinker` — bounded `ddmin` delta-debugging shrinker with strict iteration, SHA-256 visited-set cycle, and wall-time caps (343 exec LOC). | `std`, `velum::crypto` | [funcs-runner.md](wiki-local/funcs-runner.md) |
| `src/path_guard.rs` | `PathGuard` — pure-`std` symlink & Windows `FILE_ATTRIBUTE_REPARSE_POINT` ancestor/leaf validator, NTFS `.git`/`.sigillum`, ADS, DOS device, `store_dir`, MCP `corpus_dir` confinement, and `promote --dest` containment guard (482 exec LOC). | `std`, `velum::root` | [funcs-runner.md](wiki-local/funcs-runner.md) |
| `src/corpus.rs` | `RegressionCorpus` — externalized store (`reproducers/`, `receipts/`), SHA-256 deduplication, cross-process `StoreLock`, atomic write with Windows retry, read-only `inspect`, symlink/reparse-safe replay & seed loading, and CLI-only `promote` via `create_new` (483 exec LOC). | `std`, `path_guard`, `velum::crypto`, `velum::json` | [funcs-runner.md](wiki-local/funcs-runner.md) |
| `src/dual_runner.rs` | `DualBinaryRunner` — runs `--ref-cmd` vs `--target-cmd` as argv arrays under `velum::os_tools::run_with_deadline`, enforces zero-budget/zero-case/git-provenance fail-closed & checked/clamped campaign deadlines across shrinking, and replays corpus within `wait_ms` with optional read-only `write_receipt: false` (487 exec LOC). | `std`, `adapters`, `compare`, `mutator`, `shrinker`, `corpus`, `receipt`, `velum::crypto`, `velum::os_tools` | [funcs-runner.md](wiki-local/funcs-runner.md) |
| `src/git_exec.rs` | `TrustedGit` — pure-`std`, `#![forbid(unsafe_code)]` trusted OS `git` binary resolver (fixed system paths, never `PATH` `.cmd`/`.bat`), cleared-env execution scrubbing all `GIT_*` case-insensitively, trusted `PATH` pinning, `GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL=NUL`/`/dev/null`, `-c core.fsmonitor=false`, and pure-Rust Windows `core.autocrlf` lookup respecting local `.git/config` (incl. linked worktrees) before trusted `<GitInstallDir>/etc/gitconfig` (431 exec LOC). | `std`, `velum::os_tools`, `velum::root` | [funcs-adapters-and-servers.md](wiki-local/funcs-adapters-and-servers.md) |
| `src/adapters/mod.rs` | `AdapterProbe` — probes trusted OS `git` (`TrustedGit`), `proptest`, and `cargo-fuzz`, emits 5-state `ToolLedgerState`, provides curated non-secret `base_env_allowlist`, and exports checked/clamped timeout helpers (234 exec LOC). | `std`, `git_exec`, `velum::json`, `velum::os_tools` | [funcs-adapters-and-servers.md](wiki-local/funcs-adapters-and-servers.md) |
| `src/adapters/proptest.rs` | `ProptestAdapter` — out-of-process `cargo test` driver with deterministic `PROPTEST_SEED`, dash-filter guard (`-- <filter>`), store validation, zero-timeout & git-provenance fail-closed, clamped `Instant` timeout, case-count extraction, and fail-closed zero-case check (349 exec LOC). | `std`, `adapters`, `corpus`, `receipt`, `velum::os_tools` | [funcs-adapters-and-servers.md](wiki-local/funcs-adapters-and-servers.md) |
| `src/adapters/cargo_fuzz.rs` | `CargoFuzzAdapter` — offline time-bounded (`--max-seconds`, `--max-runs`) `cargo fuzz run` driver with leading-`-` target guard, store validation, per-run `Drop`-cleaned artifact dirs, symlink-safe crash harvesting, zero-budget & git-provenance fail-closed, and honest `NOT_INSTALLED` / `UNSUPPORTED_ENV` reporting (394 exec LOC). | `std`, `adapters`, `corpus`, `path_guard`, `receipt`, `velum::crypto`, `velum::os_tools` | [funcs-adapters-and-servers.md](wiki-local/funcs-adapters-and-servers.md) |
| `src/receipt.rs` | `DivergenceReceipt` — isolated temp `GIT_INDEX_FILE` + `GIT_OBJECT_DIRECTORY` (with `GIT_ALTERNATE_OBJECT_DIRECTORIES`) + 19-dotdir ephemeral `core.excludesFile` 60 s deadline-bounded `git_tree` provenance stamper via `TrustedGit::run_in_repo` (zero `.git/objects/` or `.git/index` writes; clean repos with sibling tool stores always emit `HEAD^{tree}`), `provenance_failed` fail-closed guard, compact `<= 2048` B shaping, and lock-serialized symlink-safe Schema v1 receipt persistence (446 exec LOC). | `std`, `adapters`, `corpus`, `git_exec`, `path_guard`, `velum::compact`, `velum::crypto`, `velum::json`, `velum::os_tools`, `velum::root` | [funcs-adapters-and-servers.md](wiki-local/funcs-adapters-and-servers.md) |
| `src/ready.rs` | `ReadyProbe` — per-call `resolve_project_root` (`$HOME`/root refusal), validated `store_dir`, and read-only 5-state `HealthState` and 5-state `ToolLedgerState` envelope (135 exec LOC). | `std`, `adapters`, `corpus`, `velum::compact`, `velum::health`, `velum::json`, `velum::root` | [funcs-adapters-and-servers.md](wiki-local/funcs-adapters-and-servers.md) |
| `src/cli.rs` | `CliRunner` — pure-`std` CLI flag parser (`--seed <= i64::MAX`, validated `--store-dir`) and dispatcher for `ready`, `run`, `replay`, `proptest`, `fuzz`, and `promote` with exit codes `0`/`1`/`2` (469 exec LOC). | `std`, domain modules, `velum::json` | [funcs-adapters-and-servers.md](wiki-local/funcs-adapters-and-servers.md) |
| `src/mcp.rs` | `BilanxMcpHandler` — strict-typed MCP tool schema registration and dispatch (`bilanx_ready`, `bilanx_run`, zero-write `bilanx_replay`, `bilanx_fuzz`; never exposing `promote`, disallowing caller `store_dir` on mutating tools, confining `corpus_dir` inside `project_root`) (472 exec LOC). | `std`, domain modules, `path_guard`, `velum::json`, `velum::mcp`, `velum::root` | [funcs-adapters-and-servers.md](wiki-local/funcs-adapters-and-servers.md) |
| `src/velum/mod.rs` | Valid subset `Velum v0.3.5` manifest (`#![allow(dead_code)]` + `pub mod ...;` only; verified by `velum embed-check`). | `std`, `velum/*` | [libraries-internal.md](wiki-local/libraries-internal.md) |
| `src/velum/{compact,crypto,fence,health,json,json_parse,mcp,mcp_dispatch,os_tools,os_tools_resolve,root,stamp,unicode,unicode_nfkc,unicode_tables}.rs` | Verbatim embedded `Velum v0.3.5` core subset (15 leaf files + `mod.rs`), verified against `Velum/conformance/core-stamps.txt` (`stamp=8f7c6b9244b5cd34af49e9bf2d7918cd45f75a15e0ca6f70845e387f883c0756`). | `std`, `super::*` | [libraries-internal.md](wiki-local/libraries-internal.md) |

---

## Test Suites (`tests/`)

| Path | Purpose | Deps | Wiki Link |
| :--- | :--- | :--- | :--- |
| `tests/zero_deps.rs` | Enforces empty dependency tables in `Cargo.toml`, `Cargo.lock` package count == `1`, `#![forbid(unsafe_code)]`, and zero unresolved TODOs. | `std` | [libraries-external.md](wiki-local/libraries-external.md) |
| `tests/velum_copy.rs` | Verifies per-file SHA-256 parity of all 15 embedded `src/velum/` leaf files against `Velum v0.3.5` plus subset `mod.rs`. | `std`, `bilanx::velum` | [libraries-internal.md](wiki-local/libraries-internal.md) |
| `tests/dual_binary_diff.rs` | Verifies 1-byte divergence capture, bounded shrinking, `input_sha256` persistence, replay `FAIL -> PASS` after fix, `--compare bytes/text-lf/canonical-json`, `{input}` temp files, `promote` `create_new`, and `cases_executed == 0 -> FAIL`. | `std`, `bilanx` | [funcs-runner.md](wiki-local/funcs-runner.md) |
| `tests/shrinker_and_edge_cases.rs` | Verifies non-UTF-8 binary dumps, infinite-hang target termination + tree-kill, shrinker worst-case cycle/iteration/time cap termination, and deterministic seed repeatability. | `std`, `bilanx` | [funcs-runner.md](wiki-local/funcs-runner.md) |
| `tests/mock_adapters.rs` | Verifies `proptest` and `cargo-fuzz` deterministic mock CLI harnesses, offline/time-bounded args, crash artifact harvesting, zero-case refusal, and honest `NOT_INSTALLED` / `UNSUPPORTED_ENV` ledger reporting. | `std`, `bilanx` | [funcs-adapters-and-servers.md](wiki-local/funcs-adapters-and-servers.md) |
| `tests/conventions_and_mcp.rs` | Verifies all 4 Shared Standalone Conventions (`$HOME`/root refusal, compact `<= 2048` B + `verbose: true`, 5-state `HealthState`, bounded `wait_ms`), zero `.git/index` mutation during `git_tree` stamping, MCP dispatch, and strict `bilanx-mcp` CLI flag exit-`2` enforcement (`B-P2-5`). | `std`, `bilanx` | [funcs-adapters-and-servers.md](wiki-local/funcs-adapters-and-servers.md) |
| `tests/qa_pass1_regressions.rs` | Pass #1 Adversarial QA regressions (`B1–B5`): zero `.git/objects/` writes on read-only `bilanx_replay` & stamping, `u64::MAX` checked timeout safety, campaign deadline enforcement during shrinking, and 6-way concurrent corpus persistence. | `std`, `bilanx` | [v0.2.1.md](wiki-local/versions/v0.2.1.md) |
| `tests/qa_pass2_regressions.rs` | Pass #2 Adversarial QA regressions (`B-P2-1`..`B-P2-4`): symlink/junction/reparse-point refusal in corpus, seeds, promote, and MCP `corpus_dir` confinement; `promote --dest` and `store_dir` guards against `.git`/`.sigillum`, ADS, DOS devices, and mutating MCP override; 60 s git provenance timeout & fail-closed on git failure. | `std`, `bilanx` | [v0.2.4.md](wiki-local/versions/v0.2.4.md) |
| `tests/c1_git_scrub.rs` | Combined Suite #1 `C1-RT-4` regression tests proving `GIT_CONFIG_COUNT`/`core.fsmonitor` (uppercase & lowercase), `GIT_CONFIG_GLOBAL`, repo-local `.git/config` `core.fsmonitor`, and poisoned `PATH` `git.cmd`/`.bat` never execute during `bilanx run` or `bilanx ready`. | `std`, `bilanx` | [v0.2.6.md](wiki-local/versions/v0.2.6.md) |
| `tests/c2_regressions.rs` | Combined Suite #2 `C2-E2E-1` regression tests proving `bilanx run` preserves Windows `core.autocrlf` from trusted `<GitInstallDir>/etc/gitconfig`, emits exact `HEAD^{tree}` on CRLF clean checkouts after mtime touches and in linked worktrees, respects local `core.autocrlf=false`, refuses symlink/reparse `etc`, and keeps `core.fsmonitor` blocked. | `std`, `bilanx` | [v0.2.8.md](wiki-local/versions/v0.2.8.md) |
| `tests/mr2_regressions.rs` | Meta-Adversarial Review #2 `MR2-S-7` regression suite proving all 19 shared suite tool-state dotdirs are excluded from untracked ephemeral `git_tree` staging (clean repos with sibling tool stores + `.git/info/exclude` emit exact `HEAD^{tree}` with zero `.git/index` or `.git/objects/` mutation). | `std`, `bilanx` | [v0.2.10.md](wiki-local/versions/v0.2.10.md) |
