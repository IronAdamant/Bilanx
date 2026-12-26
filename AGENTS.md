# Bilanx — Agent Contract (`AGENTS.md`)

**Bilanx (`v0.1.0`)** is a standalone, pure-`std`, zero-external-dependency Rust differential equivalence runner, bounded delta-debugging shrinker, and property/fuzz oracle (**Mem-Harness Backend `#17`**). It ships two binaries: `bilanx` (CLI) and `bilanx-mcp` (stdio JSON-RPC 2.0 MCP server, supporting `--read-only`).

Read [README.md](README.md) for the plain-English overview, [COMPLETE_PROJECT_DOCUMENTATION.md](COMPLETE_PROJECT_DOCUMENTATION.md) before any code change, and [wiki-local/spec-project.md](wiki-local/spec-project.md) for the full specification.

---

## Hard Invariants

1. **Zero external dependencies (`tests/zero_deps.rs`):** `[dependencies]`, `[dev-dependencies]`, and `[build-dependencies]` stay empty; `Cargo.lock` contains strictly `1` package (`bilanx`).
2. **Rust toolchain & memory safety:** `rust-toolchain.toml` pins `1.83.0` (`edition = "2021"`). Crate roots and binaries enforce `#![forbid(unsafe_code)]`.
3. **Modularity ceiling:** Keep every non-verbatim Rust module in `src/` strictly `<500` executable LOC, single-purpose, one primary domain type per file, and zero unresolved `TODO`s.
4. **Verbatim embedded core (`tests/velum_copy.rs`, never hand-edit):** `src/velum/` embeds 15 leaf files + `mod.rs` (16 files) matching **Velum v0.3.5 / v0.3.6** (`velum embed-check src/velum` passes against `v0.3.6` because `git_config.rs` is not in Bilanx's subset).
5. **Fail-closed denominator & deadlines (`src/dual_runner.rs`, `src/shrinker.rs`):**
   - `cases_executed == 0` or zero-budget campaigns **always** fail (`exit 1`, never false-green `PASS`).
   - Deterministic pure-`std` `SplitMix64`/`xoshiro256**` PRNG (`--seed <= i64::MAX`) and bounded `ddmin` shrinker with strict iteration, SHA-256 cycle, and wall-time caps (`--max-shrink-steps`, `--shrink-timeout-ms`, `--max-seconds`, `--case-timeout-ms`).
   - Every child process runs under `velum::os_tools::run_with_deadline` with process-tree cleanup on timeout.
6. **Externalized store & CLI-only `promote` (`src/corpus.rs`, `src/path_guard.rs`):**
   - Reproducers and receipts persist to `--store-dir` / `BILANX_STORE_DIR` (standalone default `<repo>/.bilanx/`), locked across processes (`StoreLock`), with symlink/reparse/ADS/DOS-device/NTFS-`.git`/`.sigillum` refusal.
   - `bilanx promote` uses atomic `create_new(true)` to copy one minimized reproducer into `tests/corpus/` (strictly CLI-only — never exposed over MCP).
   - `bilanx_replay` over MCP advertises `read_only_hint: true` and passes `write_receipt: false` (zero disk writes).
7. **Lock-free, zero-pollution Git (`src/git_exec.rs`, `src/receipt.rs`):** Resolves trusted OS `git` strictly from fixed system locations, scrubs all `GIT_*` env vars via `env_clear()`, prepends `-c core.fsmonitor=false -c gc.auto=0 -c maintenance.auto=false`, and stamps `git_tree` using private temp `GIT_INDEX_FILE` + ephemeral `GIT_OBJECT_DIRECTORY` (with `GIT_ALTERNATE_OBJECT_DIRECTORIES`) + 19-dotdir `core.excludesFile` (zero `.git/index` or `.git/objects/` writes).
8. **No runner auto-installs:** Optional `cargo-fuzz` and `proptest` (`cargo test`) run out-of-process with offline/time-bounded flags; missing tools report `NOT_INSTALLED` or `UNSUPPORTED_ENV` honestly.
9. **Four Shared Standalone Conventions:**
   - Per-call `project_root` resolving nearest `.git` root; refuses `$HOME` and filesystem roots unless `--allow-home-root` / `allow_home_root: true`.
   - Compact-by-default JSON (`<= 2 KiB` via `velum::compact`) with `truncated_count` & `verbose_hint`; `--verbose` / `verbose: true` for full payloads.
   - 5-state `HealthState` (`UNINDEXED | INDEXING | READY_EMPTY | READY | ERROR`) strictly distinct from 5-state `ToolLedgerState` (`git`, `proptest`, `cargo-fuzz`).
   - Bounded synchronous `wait_ms` (default `5000 ms`, MCP cap `60_000 ms`).

---

## CLI Surface (`bilanx`)

```sh
bilanx ready [--project-root DIR] [--allow-home-root] [--store-dir DIR] [--verbose] [--json]
bilanx run --ref-cmd CMD --target-cmd CMD [--compare bytes|text-lf|canonical-json] [--generator bytes|utf8|json|corpus] [--cases N] [--seed N] [--max-seconds S] [--case-timeout-ms MS] [--max-shrink-steps N] [--shrink-timeout-ms MS] [--corpus-dir DIR] [--project-root DIR] [--allow-home-root] [--store-dir DIR] [--verbose] [--json]
bilanx replay --ref-cmd CMD --target-cmd CMD [--compare bytes|text-lf|canonical-json] [--wait-ms MS] [--case-timeout-ms MS] [--project-root DIR] [--allow-home-root] [--store-dir DIR] [--verbose] [--json]
bilanx proptest [--seed N] [--filter PATTERN] [--timeout-secs S] [--project-root DIR] [--allow-home-root] [--store-dir DIR] [--verbose] [--json]
bilanx fuzz --target NAME [--max-seconds S] [--max-runs N] [--project-root DIR] [--allow-home-root] [--store-dir DIR] [--verbose] [--json]
bilanx promote --id ID [--dest DIR] [--project-root DIR] [--allow-home-root] [--store-dir DIR] [--json]
```

**Exit codes:** `0` = `cases_executed >= 1 && divergences_found == 0` / ready / promoted / help; `1` = divergence/crash, `cases_executed == 0`, timeout/runner error, `$HOME`/root refusal, or promote collision/not-found; `2` = CLI usage, UTF-8/JSON, or I/O error.

---

## MCP Surface (`bilanx-mcp`)

Newline-delimited JSON-RPC 2.0 over stdio (`velum::mcp`). Accepts optional `--read-only` (denies write tools), `--help`, `--version`; exits `2` on unknown CLI args. Disallows caller `store_dir` overrides on mutating tools and confines `corpus_dir` inside `project_root`.

| Tool | `read_only_hint` | Write Scope | Purpose |
| :--- | :---: | :--- | :--- |
| `bilanx_ready` | `true` | None | Reports 5-state corpus `HealthState` + 5-state `tool_ledger` (`git`, `proptest`, `cargo-fuzz`). |
| `bilanx_run` | `false` | External store only | Bounded dual-binary differential campaign with shrinking and deduplicated reproducer storage. |
| `bilanx_replay` | `true` | None | Zero-write replay of persisted regression corpus within `wait_ms` (max `60_000 ms`). |
| `bilanx_fuzz` | `false` | External store only | Offline time/run-bounded `cargo-fuzz` campaign with crash harvesting. |

---

## Storage & Suite Integration

- **Standalone store default:** `<repo>/.bilanx/` (`reproducers/`, `receipts/`, overridden by `--store-dir` or `BILANX_STORE_DIR`).
- **Mem-Harness (`default-harness.json`, Backend `#17`):** Launches `bilanx-mcp`, routes `BILANX_STORE_DIR` to `~/.mem-harness/projects/<project-id>/bilanx`, and wires differential checks into `harness_verify_diff`.
- **Adsertio & Praxis:** `Adsertio` validates passive `bilanx:` receipt pointers (`cases_executed >= N && divergences_found == 0` bound to `git_tree`); `Praxis` exposes `bilanx_replay` as a built-in oracle pack.

---

## Acceptance Gates

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```
