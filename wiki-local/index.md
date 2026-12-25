# Bilanx — Wiki Index

Local engineering documentation for **Bilanx** (Differential Equivalence & Property-Fuzz Oracle MCP — Backend `#17`).

---

## Architecture Overview

```mermaid
flowchart TD
    user["Developer CLI / MCP Client / Mem-Harness"] --> cli["bilanx CLI (src/cli.rs)"]
    user --> mcp["bilanx-mcp Stdio Server (src/mcp.rs)"]
    cli --> root["Root & $HOME Guard (src/velum/root.rs)"]
    mcp --> root
    cli --> ready["Ready Probe (src/ready.rs)"]
    mcp --> ready
    cli --> dual["Dual-Binary Runner (src/dual_runner.rs)"]
    mcp --> dual
    mut["Deterministic PRNG Mutator (src/mutator.rs)"] --> dual
    guard["Path & Symlink Guard (src/path_guard.rs)"] --> corpus
    guard --> mcp
    corpus["External Regression Corpus (src/corpus.rs)"] --> dual
    dual --> cmp["Output Comparator: bytes / text-lf / canonical-json (src/compare.rs)"]
    cmp -->|"Divergence Found"| shrink["Bounded Delta Shrinker (src/shrinker.rs)"]
    shrink --> corpus
    cli --> prop["Proptest CLI Adapter (src/adapters/proptest.rs)"]
    cli --> fuzz["Offline Cargo-Fuzz Adapter (src/adapters/cargo_fuzz.rs)"]
    mcp --> fuzz
    fuzz --> corpus
    dual --> receipt["Divergence Receipt & Temp-Index Stamper (src/receipt.rs)"]
    prop --> receipt
    fuzz --> receipt
    receipt --> compact["Compact Response Shaper (src/velum/compact.rs)"]
    gitexec["Trusted OS Git Exec (src/git_exec.rs)"] --> receipt
    gitexec --> ready
    receipt -->|"bilanx: receipt pointer"| adsertio["Adsertio Claim Verifier"]
    corpus -->|"bilanx_replay oracle pack"| praxis["Praxis Canary Evaluator"]
```

---

## Wiki Pages

| Page | Purpose |
| :--- | :--- |
| [spec-project.md](spec-project.md) | Complete engineering specification: dual-binary runner, mutator, bounded shrinker, `proptest`/`cargo-fuzz` adapters, CLI/MCP contracts, JSON schemas, and acceptance criteria. |
| [glossary.md](glossary.md) | First-principles definitions of differential testing, shrinking, corpus, and suite terms. |
| [libraries-internal.md](libraries-internal.md) | `<500` LOC internal modules (`src/`) and embedded `Velum v0.3.5` core subset (`src/velum/`). |
| [libraries-external.md](libraries-external.md) | Zero external Rust crate policy + presence-gated out-of-process adapters (`cargo-fuzz`, `proptest`, `git`). |
| [funcs-runner.md](funcs-runner.md) | First-principles function reference for `compare`, `mutator`, `shrinker`, `corpus`, and `dual_runner`. |
| [funcs-adapters-and-servers.md](funcs-adapters-and-servers.md) | First-principles function reference for `adapters/`, `receipt`, `ready`, `cli`, and `mcp`. |
| [todo-wiki.md](todo-wiki.md) | Phased implementation and verification checklist. |
| [versions/v0.1.0.md](versions/v0.1.0.md) | Phase 0.0 specification log (`2026-12-25`). |
| [versions/v0.2.0.md](versions/v0.2.0.md) | Phases 1–3 standalone implementation and verification log (`2026-12-25`). |
| [versions/v0.2.1.md](versions/v0.2.1.md) | Pass #1 Adversarial QA remediation log (`B1–B5`, `2026-12-25`). |
| [versions/v0.2.2.md](versions/v0.2.2.md) | Embedded `Velum v0.3.1` core subset sync log (`2026-12-25`). |
| [versions/v0.2.3.md](versions/v0.2.3.md) | Embedded `Velum v0.3.2` core subset sync log (`2026-12-25`). |
| [versions/v0.2.4.md](versions/v0.2.4.md) | Pass #2 Adversarial QA remediation log (`B-P2-1`..`B-P2-5`, `2026-12-25`). |
| [versions/v0.2.5.md](versions/v0.2.5.md) | Embedded `Velum v0.3.3` core subset sync log (`2026-12-25`). |
| [versions/v0.2.6.md](versions/v0.2.6.md) | Combined Suite #1 `C1-RT-4` trusted OS `git` & `GIT_*`/`fsmonitor` scrubbing log (`2026-12-25`). |
| [versions/v0.2.7.md](versions/v0.2.7.md) | Embedded `Velum v0.3.4` core subset sync log (`2026-12-25`). |
| [versions/v0.2.8.md](versions/v0.2.8.md) | Combined Suite #2 `C2-E2E-1` Windows `core.autocrlf` preservation log (`2026-12-25`). |
| [versions/v0.2.9.md](versions/v0.2.9.md) | Embedded `Velum v0.3.5` core subset sync log (`2026-12-25`). |
| [versions/v0.2.10.md](versions/v0.2.10.md) | Meta-Adversarial Review #2 `MR2-S-7` 19-dotdir `git_tree` exclusion log (`2026-12-25`). |

---

## Top-Level Repository Documents

| Document | Purpose |
| :--- | :--- |
| [README.md](../README.md) | Plain-English overview, CLI/MCP quickstart, zero-dep guarantee, standalone vs. Mem-Harness integration. |
| [COMPLETE_PROJECT_DOCUMENTATION.md](../COMPLETE_PROJECT_DOCUMENTATION.md) | Full file table (`path \| purpose \| deps \| wiki link`) and modularity ledger. |
| [LLM_Development.md](../LLM_Development.md) | Append-only chronological development log and phase table. |
