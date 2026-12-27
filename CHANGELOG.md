# Changelog

All notable changes to **Bilanx** (Differential Equivalence Runner, Bounded Delta-Debugging Shrinker & Property/Fuzz Oracle — Backend `#17`) are documented in this file.

## [Unreleased] - 2026-12-28

### Fixed & Updated
- **Temp-Index Stamper & `Velum v0.3.7` Sync (`1445551`):** Expanded `SUITE_TOOL_STATE_DIRS` in `src/receipt.rs` from 19 to 26 excluded sibling suite state directories (adding `.hub`, `.mnema`, `.stele`, `.swarmnotes`, `.swarmwork`, `.wikifier_staging`, and `_harness`, covered by `tests/mr2_regressions.rs`) and synced embedded 16-file `src/velum/` (`root.rs`) to **`Velum v0.3.7`** (`stamp=dbeb8b01...`, **79/79** tests).
- **Cross-OS CI, macOS Hardening, MSRV & Docs (`34aa22f`, `b028958`, `188b807`, `3274a90`, `0bcb66e`, `cd50a31`, `cde9c88`):** Hardened macOS runner/path guards and 5-state `ready` JSON errors, added the 3-OS GitHub Actions workflow (`.github/workflows/ci.yml`), disabled git auto-maintenance lock races in `TrustedGit`, declared `rust-version = "1.83"` in `Cargo.toml`, and added plain-English `README.md` (with `--corpus-dir` guidance) + technical `AGENTS.md`.

## [0.1.0] - 2026-12-26

### Added
- **Pure-`std` Zero-Dependency Rust Crate (`#![forbid(unsafe_code)]`, `Cargo.lock` = 1 package):** Two binaries (`bilanx`, `bilanx-mcp`) with strictly `<500` executable LOC per module and full `wiki-local/` documentation.
- **Dual-Binary Differential Oracle (`src/dual_runner.rs`, `src/compare.rs`, `src/mutator.rs`, `src/shrinker.rs`, `src/corpus.rs`):** Compares reference vs. target binaries across exit code, stdout, stderr, and deterministic modes; deterministic PRNG input mutator; bounded delta-debugging shrinker; externalized corpus and reproducer replay (`bilanx replay`).
- **Presence-Gated Property & Fuzz Adapters (`src/adapters/`):** Out-of-process adapters for `proptest` (`cargo test`) and `cargo-fuzz` with honest 5-state `tool_ledger` and zero auto-installation.
- **Ephemeral `git_tree` Receipts & Shared Suite Conventions (`src/receipt.rs`, `src/ready.rs`, `src/cli.rs`, `src/mcp.rs`):** Embedded 16-file **`Velum v0.3.6`** core subset (`stamp=8f7c6b92...`), 19-dotdir excluded `TempGitIndex` stamping (zero `.git/index` or `.git/objects/` mutation), 5-state `HealthState`, per-call `project_root`, compact-by-default MCP output, `>4 MiB` MCP `-32600` primitive `id` preservation, and strict JSON-RPC 2.0 `id` validation.

### Security & Adversarial Hardening
- Completed Pass #1 Adversarial QA (`B1–B5`), Meta-Review #1, Pass #2 Adversarial QA (`B-P2-1..5`), Combined Suites #1 & #2 (`C1-RT-4`, `C2-CB-7`, `C2-E2E-1`), and Meta-Review #2 (`MR2-S-7`), verified at **78/78** tests passing.
