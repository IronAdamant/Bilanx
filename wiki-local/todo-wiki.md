# Bilanx — Implementation & Wiki Checklist

> **Zero-TODO Policy:** Unresolved `// TODO` markers are forbidden in committed source code. Every code change MUST update `COMPLETE_PROJECT_DOCUMENTATION.md`, `LLM_Development.md`, relevant `wiki-local/` pages (`funcs-*.md`), and `wiki-local/versions/`.

---

## Phase 0.0 — Specification & Wiki Bootstrap
- [x] Lock project name **`Bilanx`** and Backend `#17` (`differential-oracle`).
- [x] Author root 3-file doc set (`README.md`, `COMPLETE_PROJECT_DOCUMENTATION.md`, `LLM_Development.md`).
- [x] Author `wiki-local/spec-project.md` covering dual-binary modes (`bytes`/`text-lf`/`canonical-json`), deterministic PRNG mutator, bounded delta-debugging shrinker, `proptest`/`cargo-fuzz` adapters, externalized corpus, CLI/MCP contracts, JSON schemas, `Velum v0.3.0` subset, 4 Shared Standalone Conventions, and acceptance criteria.
- [x] Author `wiki-local/index.md` (with valid Mermaid `flowchart TD`), `glossary.md`, `libraries-internal.md`, `libraries-external.md`, `todo-wiki.md`, and `versions/v0.1.0.md`.
- [x] Pass `@verifier` Phase 0.0 audit cleanly.

## Phase 1 — Pure-`std` Core, Velum v0.3.0 Embed, Dual-Binary Runner & Shrinker
- [x] Create `Cargo.toml` (`bilanx`, zero external deps, `edition = "2021"`), `rust-toolchain.toml` (`1.83.0`), `.gitignore`, `LICENSE`, `Cargo.lock` (1 package).
- [x] Embed `Velum v0.3.0` 15-file subset into `src/velum/`; add `tests/zero_deps.rs` and `tests/velum_copy.rs`; verify `velum embed-check src/velum`.
- [x] Implement `src/compare.rs` (`OutputComparator`, 423 exec LOC) for `bytes`, `text-lf`, `canonical-json`, and non-UTF-8 binary diff summaries.
- [x] Implement `src/mutator.rs` (`InputMutator`, 389 exec LOC) with deterministic `SplitMix64`/`xoshiro256**` PRNG.
- [x] Implement `src/shrinker.rs` (`DeltaShrinker`, 343 exec LOC) with hard step, time, and SHA-256 cycle caps.
- [x] Implement `src/corpus.rs` (`RegressionCorpus`, 440 exec LOC) and `src/dual_runner.rs` (`DualBinaryRunner`, 475 exec LOC).
- [x] Add `wiki-local/funcs-runner.md`, `tests/dual_binary_diff.rs`, and `tests/shrinker_and_edge_cases.rs`.

## Phase 2 — `proptest` / `cargo-fuzz` Adapters & Provenance Receipts
- [x] Implement `src/adapters/mod.rs` (233 exec LOC), `src/adapters/proptest.rs` (272 exec LOC), and `src/adapters/cargo_fuzz.rs` (358 exec LOC).
- [x] Implement `src/receipt.rs` (`DivergenceReceipt`, 321 exec LOC) with private temp-index `git_tree` stamping (zero `.git/index` mutation).
- [x] Add `tests/mock_adapters.rs` verifying zero-case refusal, crash capture, and honest `NOT_INSTALLED` / `UNSUPPORTED_ENV` `tool_ledger`.

## Phase 3 — CLI/MCP Servers, Docs, Release & Install
- [x] Implement `src/ready.rs` (134 exec LOC), `src/cli.rs` (457 exec LOC), `src/mcp.rs` (367 exec LOC), `src/main.rs` (6 exec LOC), `src/bin/bilanx-mcp.rs` (33 exec LOC).
- [x] Verify all 4 Shared Standalone Conventions (`tests/conventions_and_mcp.rs`).
- [x] Update `COMPLETE_PROJECT_DOCUMENTATION.md`, `LLM_Development.md`, `wiki-local/funcs-runner.md`, `wiki-local/funcs-adapters-and-servers.md`, and `wiki-local/versions/v0.2.0.md`.
- [x] Pass `cargo fmt --check`, `cargo clippy --locked --all-targets -j 2 -- -D warnings`, `cargo test --locked -j 2`, `velum embed-check src/velum`, `cargo build --release --locked -j 2`, and `cargo install --path . --locked --force -j 2`.
- [ ] Cross-repo suite wiring (outside Bilanx repo): Backend `#17` in `Mem-Harness`, `bilanx:` adapter in `Adsertio`, `bilanx_replay` oracle pack in `Praxis`.
