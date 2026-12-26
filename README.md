# Bilanx

**Compare a reference program against your compiled binary across thousands of generated inputs—and shrink any mismatch down to the smallest failing test case.**

> **Status (`v0.1.0`):** Complete, pure-`std` Rust (`bilanx` CLI + `bilanx-mcp` stdio server), `#![forbid(unsafe_code)]`, zero external crates, verified against `Velum v0.3.6`. See [COMPLETE_PROJECT_DOCUMENTATION.md](COMPLETE_PROJECT_DOCUMENTATION.md) and [wiki-local/spec-project.md](wiki-local/spec-project.md).

---

## What It Does (Plain English)

Think of **Bilanx** (*Latin: "two-pan balance scale"*) as a **precision scale that feeds identical edge-case inputs to a simple reference model and your real production binary, flagging the first disagreement**:

- **Works on any compiled executable:** Great for parsers, codecs, state machines, and CLI tools in any language—pair an older release or simple reference script with your optimized binary and hammer both with thousands of seeded inputs.
- **Pick how outputs are compared:** Use `--compare bytes` for binary wire formats, `--compare text-lf` to ignore Windows `\r\n` vs. `\n` line-ending noise, or `--compare canonical-json` to compare JSON structurally regardless of key order.
- **Automatic shrinking & instant replay:** When outputs diverge, Bilanx trims the failing input down to a tiny minimal reproducer, saves it by SHA-256 outside your git tree, and lets you replay all saved regressions in milliseconds after a fix.
- **Never fakes a pass:** Running `0` cases always exits non-zero (`FAIL`), and missing optional tools like `cargo-fuzz` report `NOT_INSTALLED` instead of false-green `PASS`.

### Common Workflows

- **Test a rewritten parser against the old one:** `bilanx run --ref-cmd ./ref_parser --target-cmd ./target/release/parser --compare canonical-json --cases 10000 --seed 42 --json`
- **Verify all saved regressions stay fixed:** `bilanx replay --ref-cmd ./ref_parser --target-cmd ./target/release/parser --json`
- **Run a time-boxed offline fuzz check:** `bilanx fuzz --target decode_frame --max-seconds 30 --max-runs 50000 --json`

### Install from Source

Requires Rust `1.83+` (zero external dependencies):

```sh
git clone https://github.com/IronAdamant/Bilanx && cd Bilanx
cargo install --path . --locked   # installs `bilanx` and `bilanx-mcp`
bilanx ready --json
```

> Everything below this line is the **Technical Reference**.

---

## Technical Quickstart

### CLI Commands

```sh
# Readiness & runner probe (5-state HealthState + 5-state ToolLedgerState)
bilanx ready --json

# Dual-binary differential equivalence campaign with deterministic PRNG & shrinking
bilanx run \
  --ref-cmd "./specs/ref_codec" \
  --target-cmd "./target/release/codec" \
  --compare bytes \
  --cases 10000 \
  --seed 1734789123 \
  --json

# Replay persisted regression corpus against current compiled binary
bilanx replay \
  --ref-cmd "./specs/ref_codec" \
  --target-cmd "./target/release/codec" \
  --compare bytes \
  --json

# Drive workspace property tests with deterministic seed
bilanx proptest --seed 1734789123 --json

# Run time-bounded offline cargo-fuzz campaign
bilanx fuzz --target decode_frame --max-seconds 30 --max-runs 50000 --json
```

### MCP Server (`bilanx-mcp`)

`bilanx-mcp` speaks newline-delimited JSON-RPC 2.0 over stdio (`velum::mcp`) and exposes 4 tools (writing strictly to the externalized corpus/receipt store unless a human explicitly runs CLI `bilanx promote`):

| MCP Tool | Working Tree Mutation | Purpose |
| :--- | :---: | :--- |
| `bilanx_ready` | None | Probes corpus health (5-state `HealthState`) and installed runners (`cargo-fuzz`, `proptest`, `git`). |
| `bilanx_run` | External corpus only | Runs bounded dual-binary differential campaign; shrinks any divergence to a minimal reproducer. |
| `bilanx_replay` | None | Replays persisted regression corpus inputs against the current binary to prove zero regressions. |
| `bilanx_fuzz` | External corpus only | Runs a bounded offline `cargo-fuzz` campaign with `max_seconds` and `max_runs`. |

### Exit Codes

- `0` — `cases_executed >= 1` and `divergences_found == 0` / ready / help displayed.
- `1` — Divergence or crash found, `cases_executed == 0` (fail-closed), binary timeout/error, or `$HOME` root refusal.
- `2` — CLI usage error, invalid UTF-8/JSON, or I/O error.

---

## Zero-Dependency Guarantee

Bilanx is a strictly **pure-`std` Rust** binary (`rust-toolchain.toml` pinned to `1.83.0`, `edition = "2021"`):

- `[dependencies]`, `[dev-dependencies]`, and `[build-dependencies]` are all **empty**.
- `Cargo.lock` contains strictly **`1` package** (`bilanx`), enforced mechanically by `tests/zero_deps.rs`.
- `#![forbid(unsafe_code)]` at crate root.
- Pure-`std` deterministic PRNG (`SplitMix64` / `xoshiro256**`), byte/UTF-8/JSON mutator, and bounded `ddmin` delta-debugging shrinker.
- Shared primitives are embedded verbatim from **Velum v0.3.6** into `src/velum/` and cryptographically verified via `velum embed-check src/velum` and `tests/velum_copy.rs`.
- External runners (`cargo-fuzz`, `cargo test` for `proptest`) are invoked strictly out-of-process when present; Bilanx **never** auto-installs toolchains.

---

## Four Shared Standalone Conventions

1. **Per-call `project_root` & `$HOME` Guard:** Every CLI subcommand and MCP tool accepts an optional `project_root`, resolves the nearest `.git` root via `velum::root`, and hard-refuses `$HOME` and filesystem roots unless `allow_home_root: true` is passed.
2. **Compact-by-Default Outputs:** Default JSON payloads target `<= 2–4 KB` via `velum::compact` with `truncated_count` and `verbose_hint`; pass `--verbose` / `verbose: true` for full reproducer lists and raw diff details.
3. **Honest 5-State Health vs. Verification Ledger:** `bilanx ready --json` separates `HealthState` (`UNINDEXED | INDEXING | READY_EMPTY | READY | ERROR` for corpus state) from `ToolLedgerState` (`PASS | FAIL | NOT_INSTALLED | UNSUPPORTED_ENV | NOT_RUN` for `cargo-fuzz`, `proptest`, `git`).
4. **Bounded Synchronous `wait_ms` & Deadlines:** Every binary execution and replay enforces explicit per-case and overall deadlines (`wait_ms`, default `5000 ms` for replay; `--max-seconds` / `--case-timeout-ms` for campaigns) with process-tree cleanup on hang.

---

## Standalone Usage vs. Mem-Harness Integration

- **100% Standalone:** Run `bilanx` directly against any two compiled executables (Rust, C/C++, Go, Python, or mixed-language reference vs. target binaries) or connect `bilanx-mcp` to any MCP client with zero coupling to `Mem-Harness`.
- **Optional Mem-Harness Suite Integration (Backend `#17`):**
  - **Mem-Harness:** Discovers `bilanx` / `bilanx-mcp` lazily under capability `differential-oracle`, routes `BILANX_STORE_DIR` to `~/.mem-harness/projects/<repo>-<hash>/diff-oracle/` so raw fuzz corpora never bloat git history, and wires differential checks into `harness_verify_diff`.
  - **Adsertio:** Accepts passive `bilanx:` receipt pointers proving `cases_executed >= N && divergences_found == 0` stamped against `git_tree`.
  - **Praxis:** Registers `bilanx_replay` as a fast reusable regression oracle pack.
  - **Certum (Backend `#15`):** Pairs compiled-binary differential verification alongside formal mathematical proofs.

---

## Documentation Map

- [COMPLETE_PROJECT_DOCUMENTATION.md](COMPLETE_PROJECT_DOCUMENTATION.md) — Full file and module inventory.
- [LLM_Development.md](LLM_Development.md) — Chronological development log and phase tracker.
- [wiki-local/index.md](wiki-local/index.md) — Architecture diagram and complete wiki navigation.
- [wiki-local/spec-project.md](wiki-local/spec-project.md) — Full Phase 0.0 engineering specification.

---

## Licence

MIT.
