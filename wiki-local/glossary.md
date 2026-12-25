# Bilanx — Glossary

First-principles definitions for **Bilanx** (Idea 2.3, Backend `#17`).

---

- **Bounded Delta-Debugging Shrinker (`DeltaShrinker`):** Pure-`std` `ddmin`-style reducer that iteratively deletes slices/lines/JSON nodes from a diverging input until a minimal counterexample remains, guarded by hard iteration (`max_shrink_steps`), wall-time (`shrink_timeout_ms`), and visited-hash cycle caps so shrinking always terminates.
- **Canonical JSON Comparison (`--compare canonical-json`):** Equivalence mode that parses both reference and target stdout streams via `velum::json` and compares semantic JSON values independent of whitespace or object key ordering.
- **Differential Equivalence Testing:** Running two independent implementations — a simple, trusted **reference oracle (`--ref-cmd`)** and an optimized **compiled production binary (`--target-cmd`)** — on identical inputs and flagging any divergence in output, error class, or exit code.
- **Externalized Corpus Store (`BILANX_STORE_DIR`):** Out-of-repo directory (`~/.mem-harness/projects/<repo>-<hash>/diff-oracle/` when fronted, or `<repo>/.bilanx/` standalone) storing raw fuzz inputs and minimized reproducers without bloating git history.
- **`HealthState` (5-State):** Store readiness enum from `Velum v0.3.0` (`UNINDEXED | INDEXING | READY_EMPTY | READY | ERROR`), strictly distinct from verification `ToolLedgerState`.
- **`input_sha256`:** Lowercase hex SHA-256 digest (`sha256:<64-hex>`) of a raw or minimized reproducer payload, enabling deterministic deduplication and audit receipts.
- **Line-Normalized Text Comparison (`--compare text-lf`):** Equivalence mode converting `\r\n` to `\n` before comparing text CLI stdout, eliminating Windows vs. POSIX line-ending false positives.
- **Reproducer Promotion (`bilanx promote`):** Explicit CLI-only operator action copying a single tiny minimized reproducer from externalized storage into `tests/corpus/` via atomic `create_new(true)`.
- **Seeded Deterministic PRNG (`SplitMix64` / `xoshiro256**`):** Pure-`std` pseudo-random generator controlled by `--seed <u64>`, ensuring any campaign can be reproduced byte-for-byte on any OS.
- **`ToolLedgerState` (5-State):** Verification/probe status enum from `Velum` (`PASS | FAIL | NOT_INSTALLED | UNSUPPORTED_ENV | NOT_RUN`).
- **Zero-Case Refusal:** Fail-closed invariant requiring `cases_executed >= 1`; executing `0` cases (empty corpus, filtered-out `proptest`, or zero fuzz iterations) ALWAYS exits non-zero (`FAIL`).
