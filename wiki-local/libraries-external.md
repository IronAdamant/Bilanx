# Bilanx — External Dependencies & Out-of-Process Adapters

---

## 1. Zero External Rust Crate Dependencies (Hard Invariant)

Bilanx compiles strictly against the Rust standard library (`std`, `core`, `alloc`) on Rust `1.83.0` (`edition = "2021"`):

- `[dependencies]` — **EMPTY**
- `[dev-dependencies]` — **EMPTY**
- `[build-dependencies]` — **EMPTY**
- `Cargo.lock` — strictly **`1` package** (`bilanx`)
- `#![forbid(unsafe_code)]` enforced at crate root

**Mechanical Enforcement:** `tests/zero_deps.rs` verifies empty dependency tables and `Cargo.lock` package count == `1` during every `cargo test --locked` run.

---

## 2. Out-of-Process CLI Adapters (Presence-Gated, Zero Auto-Install)

Bilanx invokes external test/fuzz drivers and user-supplied compiled binaries strictly out-of-process via `velum::os_tools::run_with_deadline` (argv array execution, zero shell expansion, bounded deadlines, OS tree-kill on timeout). Bilanx **never** silently installs toolchains.

| Binary / CLI | Role | Detection Probe | Offline / Safety Posture | Missing-Binary Behavior |
| :--- | :--- | :--- | :--- | :--- |
| `git` | Private temp-index `git_tree` provenance stamping for divergence receipts. | `git --version` | `--no-optional-locks`, `GIT_OPTIONAL_LOCKS=0`, `GIT_TERMINAL_PROMPT=0`, `Stdio::null()`. | Reports `NOT_INSTALLED` in `tool_ledger` and omits/fails git-tree stamp when required. |
| `cargo` (workspace `proptest`) | Executes existing workspace property tests with deterministic `PROPTEST_SEED`. | `cargo --version` + workspace test target probe | Runs offline (`--offline` when `Cargo.lock` exists) with bounded timeout; parses executed case counts. | Reports `NOT_INSTALLED` or `NOT_RUN` honestly; `cases_executed == 0` fails closed. |
| `cargo-fuzz` (`cargo fuzz`) | Runs coverage-guided LibFuzzer campaigns against compiled workspace fuzz targets. | `cargo fuzz --version` + nightly/sanitizer check | Strictly offline & bounded (`-max_total_time`, `-runs`); artifacts directed to externalized `BILANX_STORE_DIR`. | Emits `{"tool": "cargo-fuzz", "status": "NOT_INSTALLED"}` (or `UNSUPPORTED_ENV` if sanitizer/nightly missing); never false-green `PASS`. |
| User-supplied `--ref-cmd` & `--target-cmd` | Compiled reference oracle and production target binaries under test. | Executable path check before campaign start | Invoked with argv array (never `sh -c`/`cmd /C`), ephemeral scratch dir cleaned in `Drop`, bounded `--case-timeout-ms`, arbitrary binary stdout safe. | Fails closed (`exit 1`) before executing 0 cases if either binary is missing or unexecutable. |

---

## 3. Deterministic Mock-CLI Testing Contract

- Dual-binary tests compile or spawn tiny standalone test executables verifying 1-byte divergence capture, non-UTF-8 output dumps, infinite-hang timeout kill, and replay `FAIL -> PASS`.
- Absent optional tools (`cargo-fuzz`) are tested both for honest `NOT_INSTALLED` / `UNSUPPORTED_ENV` ledger output and via deterministic mock CLI harnesses validating crash-artifact capture and zero-run fail-closed rejection.
