# Bilanx — Project Engineering Specification (Phase 0.0)

> **Project Name:** `Bilanx` (*Latin: "two-pan balance scale"*)  
> **Suite Slot:** Standalone Binary + Optional `Mem-Harness` Backend `#17` (`differential-oracle`)  
> **Source Spec:** Idea 2.3 — *Differential Equivalence and Property-Fuzz Oracle MCP*  
> **Status:** Phase 0.0 Approved Blueprint (`2026-12-25`) — No code authored yet.

---

## 1. Objective & First-Principles Motivation

End-to-end formal machine-code verification against an x86-64/ARM CPU model is prohibitively expensive for day-to-day software delivery. The highest-leverage practical substitute for compiled binaries is **Differential Equivalence Verification**:

1. Pair a simple, obviously-correct **reference oracle / spec interpreter** (or prior known-good release binary) with the optimized **compiled production binary**.
2. Feed both identical deterministic PRNG, edge-case, mutated, property-generated, or coverage-guided fuzz inputs.
3. Compare observable outputs (`stdout`, `stderr` error class, and exit code) under explicit equivalence semantics (`bytes`, `text-lf`, or `canonical-json`).
4. On any divergence, **automatically shrink** the failing input to a minimal reproducible counterexample, record its exact `seed` and `input_sha256`, persist it in an externalized regression corpus, and replay all reproducers in milliseconds after every change.

---

## 2. Non-Goals & Why Bilanx Must Be Standalone

| Existing Tool | Single-Owner Scope | Why Differential / Fuzz Equivalence Does NOT Belong There |
| :--- | :--- | :--- |
| `Probatio` | Mutation testing & fault seeding | Mutates source code to grade unit tests; does not run two independent compiled binaries against each other or shrink fuzz corpora. |
| `Certum` | Formal verification & opaque proof cache | Orchestrates SMT/BMC solvers requiring formal contract annotations; Bilanx works immediately on any compiled binary with zero formal annotations. |
| `Praxis` | RSI lesson lifecycle & canary oracle evaluation | Selects and invokes registered oracle packs (consuming `bilanx_replay`); does not implement PRNG mutation, delta shrinking, or `cargo-fuzz` orchestration. |
| `Adsertio` | Read-only claim verdict engine | Consumes passive `bilanx:` receipts; never executes target binaries or fuzzers. |

**Explicit Non-Goals:**
- Bilanx does **not** mutate target source code (unlike `Probatio`).
- Bilanx does **not** silently auto-install `cargo-fuzz`, nightly Rust toolchains, or `proptest`.
- Bilanx does **not** store bloated raw fuzz corpora inside tracked git directories unless a human explicitly promotes tiny minimized reproducers via `bilanx promote`.

---

## 3. Architectural & Modularity Invariants

- **Language & Toolchain:** Pure-`std` Rust `1.83.0` (`edition = "2021"`), `#![forbid(unsafe_code)]`.
- **Zero External Dependencies:** `[dependencies]`, `[dev-dependencies]`, and `[build-dependencies]` all empty; `Cargo.lock` contains strictly `1` package (`bilanx`); enforced by `tests/zero_deps.rs`.
- **Extreme Modularity:** Every `.rs` source file stays strictly `<500` executable LOC, defines at most **one primary domain type**, keeps control-flow nesting `<= 50 LOC`, and contains zero unresolved `// TODO` markers.
- **Root Documentation Discipline:** Strictly `README.md`, `COMPLETE_PROJECT_DOCUMENTATION.md`, and `LLM_Development.md` at root; detailed docs live exclusively in `wiki-local/` (Markdown only).

---

## 4. The Four Shared Standalone Conventions

1. **Per-Call `project_root` & `$HOME`/Root Guard (`velum::root`):**
   - Every CLI subcommand (`--project-root <path>`) and MCP tool (`project_root?: string`) resolves the nearest `.git` root (handling linked worktrees and Windows `\\?\`/NTFS paths).
   - Hard-refuses `$HOME` (`USERPROFILE`, `HOME`, `C:\Users\*`, `/Users/*`, `/home/*`) and filesystem roots (`C:\`, `/`) unless explicit `allow_home_root: true` (`--allow-home-root`) is passed.
2. **Compact-by-Default Outputs (`velum::compact`):**
   - Default CLI `--json` and MCP responses target `<= 2–4 KB` (surfacing `cases_executed`, `divergences_found`, `seed`, top reproducer metadata, and `tool_ledger`) with `truncated_count` and `verbose_hint`; pass `--verbose` / `verbose: true` for complete reproducer dumps.
3. **Unambiguous 5-State `HealthState` Distinct from `ToolLedgerState` (`velum::health` + `velum::os_tools`):**
   - `bilanx ready --json` and `bilanx_ready` emit `HealthState` (`UNINDEXED | INDEXING | READY_EMPTY | READY | ERROR`) describing the externalized corpus store (`READY_EMPTY` when 0 saved reproducers exist; `READY` when corpus entries exist; never false-green `PASS`).
   - External runners (`cargo-fuzz`, `proptest`, `git`) are reported strictly in `tool_ledger[]` with `ToolLedgerState` (`PASS | FAIL | NOT_INSTALLED | UNSUPPORTED_ENV | NOT_RUN`).
4. **Bounded Synchronous `wait_ms` & Execution Deadlines:**
   - Bilanx is an on-demand oracle rather than a background source-code indexer; accordingly, `bilanx replay` and bounded runs honor `wait_ms` (default `5000 ms` for replay; explicit `--max-seconds` and `--case-timeout-ms` for differential/fuzz campaigns) using `velum::os_tools::run_with_deadline` so stalled or infinite-looping child binaries are tree-killed cleanly on deadline and never hang a CLI or MCP turn.

---

## 5. Three Differential Execution Modes

### 5.1 Dual-Binary CLI Differential (`dual_binary`)
- Invokes `--ref-cmd <cmd...>` and `--target-cmd <cmd...>` against identical inputs delivered via stdin (or temp-file path substitution `{input}` inside an ephemeral per-case scratch dir cleaned up in `Drop`).
- **Explicit Comparison Modes (`--compare`):**
  - `bytes` (default): exact byte-for-byte stdout equality + exit code equality + stderr presence/class parity. Safe for arbitrary non-UTF-8 binary protocols (reports first mismatch byte offset + hex window, never panics on invalid UTF-8).
  - `text-lf`: normalizes `\r\n` -> `\n` before UTF-8/byte comparison so cross-platform Windows/POSIX text CLIs avoid false positives.
  - `canonical-json`: parses both stdout streams with `velum::json` and compares semantically canonicalized JSON trees (ignoring whitespace and object key order); fails immediately if one side emits invalid JSON while the other succeeds.
- **Input Generation (`src/mutator.rs`):** Deterministic `SplitMix64` / `xoshiro256**` PRNG driven by explicit `--seed` (auto-generated and logged if omitted), supporting `--generator bytes | utf8 | json | corpus`, combining seed corpus files with bit-flips, byte insertions/deletions, boundary integers (`0`, `1`, `u32::MAX`, `u64::MAX`, `-1`), empty inputs, and malformed nesting.

### 5.2 Bounded Delta-Debugging Shrinker (`src/shrinker.rs`)
- When any case diverges between `--ref-cmd` and `--target-cmd`, `DeltaShrinker` executes a `ddmin`-style binary/line/JSON-element reducer to isolate the smallest input preserving the divergence signature (same exit-code mismatch or comparison failure class).
- **Hard Termination Caps:** Enforces `max_shrink_steps` (default `256`), `shrink_timeout_ms` (default `10000 ms`), and visited-hash cycle detection (`BTreeSet<[u8; 32]>`) so pathological non-deterministic or worst-case inputs ALWAYS terminate cleanly and persist the smallest confirmed reproducer.

### 5.3 Property-Test (`proptest`) & Coverage-Guided Fuzz (`cargo_fuzz`) Adapters
- **`proptest` (`src/adapters/proptest.rs`):** Runs workspace property tests out-of-process via `cargo test` with deterministic seed propagation, parses executed test/case counts, and fails closed if `cases_executed == 0`.
- **`cargo_fuzz` (`src/adapters/cargo_fuzz.rs`):** Runs local offline time-bounded fuzzing (`cargo fuzz run <target> -- -max_total_time=<max_seconds> -runs=<max_runs>`) against real compiled fuzz targets, collects newly discovered crash/artifact files into the externalized regression corpus with `input_sha256`, and reports `NOT_INSTALLED` / `UNSUPPORTED_ENV` honestly when `cargo-fuzz` or nightly sanitizer support is unavailable.

---

## 6. Exact CLI Contract (`bilanx`)

| Subcommand | Key Flags | Writes Disk? | Exit Codes |
| :--- | :--- | :---: | :--- |
| `bilanx ready --json` | `--project-root`, `--allow-home-root`, `--store-dir`, `--verbose` | No | `0` ok, `1` fatal/refused, `2` usage/IO |
| `bilanx run` | `--ref-cmd <cmd>`, `--target-cmd <cmd>`, `--compare bytes\|text-lf\|canonical-json`, `--generator bytes\|utf8\|json\|corpus`, `--cases <n>`, `--seed <u64>`, `--corpus-dir <dir>`, `--case-timeout-ms <ms>`, `--max-shrink-steps <n>`, `--project-root`, `--store-dir`, `--verbose`, `--json` | External corpus + receipt | `0` 0 divergences (`cases >= 1`), `1` divergence / 0 cases / timeout / refused, `2` usage/IO |
| `bilanx replay` | `--ref-cmd <cmd>`, `--target-cmd <cmd>`, `--compare <mode>`, `--wait-ms <ms>`, `--case-timeout-ms <ms>`, `--project-root`, `--store-dir`, `--verbose`, `--json` | Receipt only | `0` 0 divergences (`cases >= 1`), `1` regression / empty corpus (`0` cases) / refused, `2` usage/IO |
| `bilanx proptest` | `--seed <u64>`, `--filter <pattern>`, `--timeout-secs <s>`, `--project-root`, `--verbose`, `--json` | External receipt only | `0` pass (`cases >= 1`), `1` fail / 0 cases / refused, `2` usage/IO |
| `bilanx fuzz` | `--target <name>`, `--max-seconds <s>`, `--max-runs <n>`, `--project-root`, `--store-dir`, `--verbose`, `--json` | External corpus + receipt | `0` 0 crashes (`runs >= 1`), `1` crash / 0 runs / not installed / refused, `2` usage/IO |
| `bilanx promote` | `--id <reproducer_id>`, `--dest tests/corpus/`, `--project-root` | Copies single minimized reproducer (CLI-only, `create_new`) | `0` copied, `1` exists / not found / refused, `2` usage/IO |

**Externalized Store Resolution:**
1. Explicit `--store-dir <dir>` flag.
2. `BILANX_STORE_DIR` environment variable (set by `Mem-Harness` to `~/.mem-harness/projects/<repo>-<hash>/diff-oracle/`).
3. Standalone fallback: `<repo_root>/.bilanx/`.

---

## 7. Exact MCP Contract (`bilanx-mcp`)

Transport: newline-delimited JSON-RPC 2.0 over stdio via `velum::mcp` (`MAX_LINE_BYTES = 4 MiB`, `<stored-data>` fencing, `catch_unwind` isolation).

| MCP Tool | Working Tree Mutation | Input Parameters | Purpose |
| :--- | :---: | :--- | :--- |
| `bilanx_ready` | None | `project_root?`, `allow_home_root?`, `verbose?` | Checks corpus health (5-state `HealthState`) and installed runners (`cargo-fuzz`, `proptest`, `git`) via 5-state `tool_ledger`. |
| `bilanx_run` | External corpus only | `ref_cmd` (req), `target_cmd` (req), `compare?`, `generator?`, `cases?`, `seed?`, `case_timeout_ms?`, `max_shrink_steps?`, `project_root?`, `allow_home_root?`, `verbose?` | Runs bounded dual-binary differential campaign; shrinks divergences to minimal reproducers. |
| `bilanx_replay` | None | `ref_cmd` (req), `target_cmd` (req), `compare?`, `wait_ms?`, `case_timeout_ms?`, `project_root?`, `allow_home_root?`, `verbose?` | Replays all persisted regression corpus inputs against current compiled binary. |
| `bilanx_fuzz` | External corpus only | `target` (req), `max_seconds?`, `max_runs?`, `project_root?`, `allow_home_root?`, `verbose?` | Executes bounded offline `cargo-fuzz` campaign returning structured crash/divergence summaries. |

*(`bilanx promote` is strictly CLI-only; `bilanx-mcp` never mutates repository files or `.git/index`.)*

---

## 8. Exact JSON Schemas

### 8.1 Readiness Envelope (`bilanx ready --json` / `bilanx_ready`)
```json
{
  "schema_version": 1,
  "tool": "bilanx",
  "version": "0.1.0",
  "project_root": "/abs/path/to/repo",
  "ready": true,
  "health": "READY_EMPTY",
  "state": "ready_empty",
  "summary": "Externalized corpus initialized (0 reproducers); dual-binary runner ready.",
  "fix": null,
  "reproducer_count": 0,
  "tool_ledger": [
    { "tool": "dual-binary", "status": "PASS", "evidence": "built-in pure-std runner" },
    { "tool": "proptest", "status": "NOT_RUN", "evidence": "workspace cargo test probe available" },
    { "tool": "cargo-fuzz", "status": "NOT_INSTALLED", "evidence": "cargo-fuzz not found in PATH" }
  ]
}
```

### 8.2 Structured Divergence Receipt Schema (`bilanx run|replay|fuzz --json`)
```json
{
  "schema_version": 1,
  "tool": "bilanx",
  "git_commit": "<40-hex-head-sha>",
  "git_tree": "<40-hex-working-tree-sha>",
  "mode": "dual_binary",
  "compare": "bytes",
  "seed": 1734789123,
  "cases_executed": 50000,
  "divergences_found": 1,
  "status": "fail",
  "reproducers": [
    {
      "id": "div-001",
      "input_sha256": "sha256:<64-hex>",
      "minimized_input_path": "<store>/reproducers/div-001.bin",
      "original_bytes": 412,
      "minimized_bytes": 7,
      "shrink_steps": 19,
      "ref_exit_code": 0,
      "target_exit_code": 1,
      "diff_summary": "ref exited 0 (12 bytes); target exited 1 (underflow panic)"
    }
  ],
  "tool_ledger": [
    { "tool": "dual-binary", "status": "PASS", "evidence": "50000 cases executed" }
  ],
  "truncated_count": 0,
  "verbose_hint": null
}
```
Allowed `mode` values: `"dual_binary" | "proptest" | "cargo_fuzz"`.  
Allowed `status` values: `"pass" | "fail" | "error"`.

---

## 9. Fail-Closed Invariants & Honest Threat Model

1. **Zero-Case Unconditional Refusal:** `cases_executed == 0` ALWAYS returns `status: "fail"` and `exit 1` (never passes silently on empty corpus, filtered-out `proptest`, or zero-run fuzz target).
2. **Real Compiled Binaries Only:** Executes real compiled commands via `std::process::Command` wrapped in `velum::os_tools::run_with_deadline` (no shell interpretation `sh -c`/`cmd /C` injection — argv array execution only).
3. **Temp-Dir Containment & Hang Protection:** Every per-case temp scratch directory is isolated under OS temp and cleaned in `Drop`; hanging child processes are terminated via OS process-group/tree kill on deadline without leaking handles or zombie processes.
4. **Zero `.git/index` Mutation:** Stamping `git_tree` uses a private temp copy of `.git/index` removed in `Drop`.
5. **Honest Threat Model:**
   - **Stops:** Lowering/optimization/semantic divergences between reference and production binaries, unshrunk flaky reproducers, silent 0-case false passes, git-history bloat from raw fuzz corpora, and hanging target binaries.
   - **Does NOT stop:** Shared bugs present identically in BOTH `--ref-cmd` and `--target-cmd` (mitigated by keeping `--ref-cmd` as a small, simple, independently audited spec interpreter or pairing with `Certum`).

---

## 10. Embedded `Velum v0.3.0` Core Subset (`src/velum/`)

Verbatim copy of **15 files** (14 modules + subset `mod.rs`), closed under `super::*` and verified via `velum embed-check src/velum` + `tests/velum_copy.rs`:
- `crypto.rs`, `stamp.rs` — `input_sha256` reproducer deduplication and receipt stamps.
- `json.rs`, `json_parse.rs` — Strict RFC 8259 JSON parser/serializer (also powering `--compare canonical-json` and JSON mutation).
- `unicode.rs`, `unicode_nfkc.rs`, `unicode_tables.rs`, `fence.rs` — Required by `mcp_dispatch.rs`.
- `mcp.rs`, `mcp_dispatch.rs` — Stdio JSON-RPC 2.0 MCP server engine.
- `os_tools.rs` — 5-state `ToolLedgerState`, `probe_binary`, bounded-deadline `run_with_deadline` with tree-kill cleanup.
- `root.rs`, `health.rs`, `compact.rs` (`Velum v0.3.0`) — Nearest `.git` root + `$HOME` refusal, 5-state `HealthState`, compact response shaping.

---

## 11. Suite Integration Matrix

| Integration Seam | Direction | Contract |
| :--- | :--- | :--- |
| `Mem-Harness` (Backend `#17`) | Host -> Bilanx | Lazy discovery (`differential-oracle`), externalized `BILANX_STORE_DIR`, wired into `harness_verify_diff`. |
| `Adsertio` | Bilanx -> Adsertio | Passive `bilanx:` receipt pointer verifying `cases_executed >= N && divergences_found == 0` against `git_tree`. |
| `Praxis` | Bilanx -> Praxis | `bilanx_replay` registered as a fast reusable regression oracle pack. |
| `Certum` (Backend `#15`) | Peer | Practical compiled-binary equivalence complement to formal verification. |

---

## 12. Verification & Acceptance Criteria

- [ ] Pure `std`-only Rust (`Cargo.lock` has 1 package, 0 external crates; `tests/zero_deps.rs` passes; `#![forbid(unsafe_code)]`).
- [ ] `velum embed-check src/velum` and `tests/velum_copy.rs` pass against `Velum v0.3.0`.
- [ ] Every `.rs` source file stays `<500` executable LOC with 1 primary domain type and zero unresolved TODOs.
- [ ] Deliberate 1-byte edge-case divergence between reference and target binary is caught, shrunk to minimal reproducer, persisted with exact `input_sha256`, and reported with clear `diff_summary`.
- [ ] Replaying a saved reproducer after fixing the target binary transitions cleanly from `FAIL` (`exit 1`) to `PASS` (`exit 0`).
- [ ] `cases_executed == 0` fails closed (`exit 1`) across `run`, `replay`, `proptest`, and `fuzz`.
- [ ] `--compare bytes`, `--compare text-lf`, and `--compare canonical-json` behave accurately (including arbitrary non-UTF-8 binary stdout dumps).
- [ ] Infinite-hang target binary is cleanly killed within `--case-timeout-ms` with zero leaked temp files; worst-case shrinker terminates within `max_shrink_steps` / `shrink_timeout_ms`.
- [ ] All 4 Shared Standalone Conventions pass (`$HOME` refusal, compact `<= 2–4 KB`, honest 5-state `HealthState` + `NOT_INSTALLED` `cargo-fuzz`, bounded `wait_ms`).
- [ ] `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` pass cleanly.
