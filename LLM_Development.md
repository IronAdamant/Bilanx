# Bilanx — LLM Development Log

Chronological, append-only engineering record for **Bilanx** (Idea 2.3, Backend `#17`).

---

## Phase Table

| Phase | Status | Scope | Verification Gate |
| :--- | :---: | :--- | :--- |
| **Phase 0.0** | **Complete** | Lock project name (`Bilanx`), root docs (3 files), and `wiki-local/` specification & scaffolding. | Root-only 3 docs, valid Mermaid, 100% Idea 2.3 + 4 Shared Conventions parity audited by `@verifier`. |
| **Phase 1** | **Complete** | Scaffold pure-`std` Cargo crate, embed `Velum v0.3.0` 15-file subset, build `compare`, deterministic `mutator`, bounded `shrinker`, `corpus`, and `dual_runner`. | `zero_deps`, `velum embed-check`, 1-byte divergence shrink + replay `FAIL -> PASS`, `cases_executed == 0 -> FAIL`, hang & non-UTF-8 resilience. |
| **Phase 2** | **Complete** | Implement `adapters/mod.rs`, `adapters/proptest.rs`, `adapters/cargo_fuzz.rs` (5-state `tool_ledger`), and private temp-index `receipt.rs`. | Mock adapter tests, zero `.git/index` mutation, honest `NOT_INSTALLED` / `UNSUPPORTED_ENV` ledger. |
| **Phase 3** | **Complete (Standalone)** | Implement `ready.rs`, `cli.rs`, `mcp.rs`, `main.rs`, `bin/bilanx-mcp.rs`, `funcs-*.md` wiki pages, release build & local install (`bilanx`, `bilanx-mcp`). Cross-repo `Mem-Harness`/`Adsertio`/`Praxis` wiring deferred to suite-integration pass. | `cargo fmt --check`, `cargo clippy --locked --all-targets -j 2 -- -D warnings`, `cargo test --locked -j 2`, `velum embed-check src/velum`, release build & install. |

---

## 2026-12-25 — Phase 0.0: Specification & `wiki-local/` Bootstrap (`v0.1.0`)

- Locked project name **`Bilanx`** (Latin: *"two-pan balance scale"*) as standalone Backend `#17` (`differential-oracle`) per user-approved master implementation plan.
- Created strict 3-file root documentation set (`README.md`, `COMPLETE_PROJECT_DOCUMENTATION.md`, `LLM_Development.md`) with zero stray `.md`/`.txt` files.
- Authored complete `wiki-local/` scaffolding (`spec-project.md`, `index.md`, `glossary.md`, `libraries-internal.md`, `libraries-external.md`, `todo-wiki.md`, `versions/v0.1.0.md`).
- Captured every engineering contract from Idea 2.3 and `implementation_plan.md`:
  - Pure-`std`, zero-external-dependency Rust (`Cargo.lock` = 1 package, `#![forbid(unsafe_code)]`, `<500` executable LOC & 1 primary domain type per file).
  - Dual-binary differential execution (`--ref-cmd` vs `--target-cmd`) under explicit `--compare bytes | text-lf | canonical-json` with non-UTF-8 safety and `velum::os_tools::run_with_deadline` hang protection.
  - Pure-`std` deterministic `SplitMix64`/`xoshiro256**` mutator + bounded `ddmin` delta-debugging shrinker persisting minimal reproducers with `input_sha256` to externalized storage.
  - Out-of-process `proptest` and offline time-bounded `cargo-fuzz` adapters with 5-state `ToolLedgerState` and unconditional `cases_executed == 0 -> FAIL`.
  - All 4 Shared Standalone Conventions (`project_root` with `$HOME`/root refusal, compact `<= 2–4 KB` default responses, 5-state `HealthState` distinct from `ToolLedgerState`, bounded `wait_ms` & per-case deadlines).
- No `src/` or `Cargo.toml` created yet; ready for Phase 0.0 verification and Phase 1 execution.

---

## 2026-12-25 — Phases 1–3: Standalone Pure-`std` Implementation & Verification (`v0.2.0`)

- Scaffolded pure-`std` Rust `1.83.0` (`edition = "2021"`) crate (`Cargo.toml`, `Cargo.lock` = 1 package `bilanx`, `rust-toolchain.toml`, `.gitignore`, `LICENSE`) enforcing `#![forbid(unsafe_code)]`.
- Embedded the exact 15-file `Velum v0.3.0` core subset verbatim into `src/velum/` (`compact`, `crypto`, `fence`, `health`, `json`, `json_parse`, `mcp`, `mcp_dispatch`, `os_tools`, `root`, `stamp`, `unicode`, `unicode_nfkc`, `unicode_tables`, plus subset `mod.rs`), passing `velum embed-check src/velum` (`match=true, release=0.3.0, copy_kind=subset`) and `tests/velum_copy.rs`.
- Implemented all 15 planned source modules strictly under 500 executable LOC each with 1 primary domain type per file and zero unresolved TODOs:
  - Core runner (`src/compare.rs`, `src/mutator.rs`, `src/shrinker.rs`, `src/corpus.rs`, `src/dual_runner.rs`): explicit `bytes`/`text-lf`/`canonical-json` comparison, non-UTF-8 hex diffs, `SplitMix64`/`xoshiro256**` generator/mutator, bounded `ddmin` shrinker with step/timeout/SHA-256 visited-set caps, externalized SHA-256 corpus with atomic writes and CLI-only `create_new` promotion, and argv-only dual-binary execution + replay under `velum::os_tools::run_with_deadline`.
  - Adapters & provenance (`src/adapters/mod.rs`, `src/adapters/proptest.rs`, `src/adapters/cargo_fuzz.rs`, `src/receipt.rs`): out-of-process `proptest` and offline time-bounded `cargo-fuzz` drivers with honest 5-state `ToolLedgerState`, crash harvesting, unconditional `cases_executed == 0 -> FAIL`, and private temp-index `git_tree` stamping (zero `.git/index` mutation).
  - Standalone servers (`src/ready.rs`, `src/cli.rs`, `src/mcp.rs`, `src/lib.rs`, `src/main.rs`, `src/bin/bilanx-mcp.rs`): all 4 Shared Standalone Conventions (`$HOME`/root refusal, compact `<= 2048` B default + `verbose: true`, read-only 5-state `HealthState`, bounded `wait_ms` & timeouts) and 4-tool MCP JSON-RPC 2.0 server (`bilanx_ready`, `bilanx_run`, `bilanx_replay`, `bilanx_fuzz`).
- Authored 6 comprehensive integration test suites (`tests/zero_deps.rs`, `tests/velum_copy.rs`, `tests/dual_binary_diff.rs`, `tests/shrinker_and_edge_cases.rs`, `tests/mock_adapters.rs`, `tests/conventions_and_mcp.rs`) and wiki docs (`wiki-local/funcs-runner.md`, `wiki-local/funcs-adapters-and-servers.md`, `wiki-local/versions/v0.2.0.md`).
- Verified `cargo fmt --check`, `cargo clippy --locked --all-targets -j 2 -- -D warnings`, `cargo test --locked -j 2` (63 passed, 0 failed), `velum embed-check src/velum`, `cargo build --release --locked -j 2`, and `cargo install --path . --locked --force -j 2`.

---

## 2026-12-25 — Independent Audit Hardening (`verifier-3` P1/P2 Fixes)

- **Per-run `cargo-fuzz` artifact dirs & zero-budget fail-closed (`src/adapters/cargo_fuzz.rs`, `src/dual_runner.rs`):** Replaced shared `<store>/fuzz-artifacts/<target>/` with `TempArtifactDir` cleaned in `Drop` after harvesting into `RegressionCorpus` so stale `crash-*` files never poison subsequent clean runs; explicit `max_seconds == 0`, `max_runs == 0`, `wait_ms == 0`, or `case_timeout_ms == 0` now fail closed instead of clamping to `1`.
- **Zero-write MCP `bilanx_replay` (`src/dual_runner.rs`, `src/mcp.rs`):** Added `ReplayConfig::write_receipt` (`true` for CLI, `false` for MCP `bilanx_replay`) so `read_only_hint: true` performs zero disk writes.
- **Symlink-safe `promote` containment (`src/corpus.rs`):** `resolve_contained_dest` now walks every ancestor via `symlink_metadata` (refusing symlinks), canonicalizes the deepest existing ancestor against canonical `project_root`, and re-verifies canonical containment after directory creation before `create_new(true)`.
- **Strict MCP parameter validation (`src/mcp.rs`):** Replaced silent fallbacks with strict typed parsers rejecting blank strings (`""`, `"   "`) and wrong-typed `project_root`, booleans, and integers with `ErrorClass::InvalidParams`.
- **Lossless JSON seed fidelity (`src/mutator.rs`, `src/cli.rs`):** Masked `generate_default_seed()` to `1..=i64::MAX` and rejected explicit CLI `--seed > i64::MAX` (exit 2) so logged JSON seeds reproduce campaigns bit-for-bit.
- **Option-injection & `.bilanx/` provenance guards (`src/adapters/proptest.rs`, `src/receipt.rs`):** Rejected `-`-prefixed/NUL `proptest` filters and passed filters strictly after `--`; excluded `.bilanx/` from the temp `GIT_INDEX_FILE` (`git rm -r --cached --ignore-unmatch -- .bilanx`) prior to `write-tree`.
- Re-verified `cargo fmt --check`, `cargo clippy --locked --all-targets -j 2 -- -D warnings`, `cargo test --locked -j 2` (**64 passed, 0 failed**), `velum embed-check src/velum`, `cargo build --release --locked -j 2`, and `cargo install --path . --locked --force -j 2`.

---

## 2026-12-25 — Pass #1 Adversarial QA Remediation (`B1–B5`, `v0.2.1`)

- **B1 (Zero `.git/objects/` writes & pre-staging `.bilanx/` exclusion — `src/receipt.rs`):** Isolated `GIT_OBJECT_DIRECTORY` in the `Drop`-cleaned temp sandbox alongside `GIT_INDEX_FILE` with `GIT_ALTERNATE_OBJECT_DIRECTORIES` pointing read-only at `<git-common-dir>/objects`, and replaced `git add -A` with `git rm -r --cached --ignore-unmatch -- .bilanx` + `git add -A -- . :(exclude).bilanx`. Read-only `bilanx_replay` and provenance stamping now write zero bytes to `.git/objects/` or `.git/index` and never hash `.bilanx/` blobs.
- **B2 (Checked/clamped `Instant` timeout math — `src/adapters/mod.rs`, `src/dual_runner.rs`, `src/adapters/proptest.rs`, `src/adapters/cargo_fuzz.rs`):** Added shared `safe_timeout_secs`, `safe_timeout_ms`, and `checked_deadline` helpers clamping user budgets safely before `Instant::checked_add` and `velum::os_tools::run_with_deadline` (zero exit `101` overflow panics on `u64::MAX`).
- **B3 (Leading-`-` `cargo-fuzz --target` injection guard — `src/adapters/cargo_fuzz.rs`):** Rejected target names starting with `-` in `is_valid_target_name`, closing flag injection before `--` across both CLI and MCP `bilanx_fuzz`.
- **B4 (`proptest --timeout-secs 0` fail-closed & shrinking deadline enforcement — `src/adapters/proptest.rs`, `src/dual_runner.rs`):** Failed closed immediately when `ProptestConfig::timeout_secs == 0`, and plumbed campaign `deadline: Option<Instant>` through `EvalCtx` and `shrink_and_save` so `bilanx run --max-seconds` strictly bounds delta-debugging shrink evaluations.
- **B5 (Cross-process lock-serialized corpus & receipt writes — `src/corpus.rs`, `src/receipt.rs`):** Added pure-`std` `StoreLock` (`O_CREAT | O_EXCL` / `CREATE_NEW` with stale-lock recovery and RAII `Drop`) plus Windows rename-retry hardening in `atomic_write`, ensuring 6-way concurrent `bilanx run` processes preserve all 6 `.bin` files and all 6 `index.json` entries without loss.
- Added targeted regression tests in `tests/qa_pass1_regressions.rs` and `tests/mock_adapters.rs`, keeping every `.rs` file in `src/` and `tests/` strictly `<500` executable LOC.


---

## 2026-12-25 — Embedded Velum v0.3.1 Sync (`v0.2.2`)

- Synced all 14 verbatim leaf modules in `src/velum/` from `Velum v0.3.1` (`Velum/src/velum_core/`, release stamp `57a963339905385cf60c309ac8cb78658b7616b7dd707e7688bb6998c0c60884`), updating `os_tools.rs` and `root.rs` and pinning `Velum v0.3.1` SHA-256 digests in `tests/velum_copy.rs`.
- Verified `velum embed-check src/velum` (`OK (release=0.3.1 kind=subset files=15 stamp=eae077e390a277a6ad84a64345a686931d686ca9ef7a212e8303a65eab57f7dd)`), `fmt`, `clippy -D warnings`, full tests, release build, and `cargo install --force` SHA-256 parity.


---

## 2026-12-25 — Embedded Velum v0.3.2 Sync (`v0.2.3`)

- Synced all 14 verbatim leaf modules in `src/velum/` from `Velum v0.3.2` (`Velum/src/velum_core/`, release stamp `f4ba6d6991d5fd3c5dfd03c58eadefc1dbe36ba3501f7331febb59a34f9cc82a`), updating `root.rs` (`MR1-2` CWD-relative/junction root refusal & unconditional `CONIN$`/`CONOUT$`/`CLOCK$` rejection) and pinning `Velum v0.3.2` SHA-256 digests in `tests/velum_copy.rs`.
- Verified `velum embed-check src/velum` (`OK (release=0.3.2 kind=subset files=15 stamp=108ee60ee34aefe706fb2e781cafc6befa358e3c10ccb699a8292e4a0e29efb3)`), `fmt`, `clippy -D warnings`, `cargo test --locked -j 2` (**70/70 PASS**), release build & `cargo install --force` SHA-256 parity, and live `CONIN$` refusal under `--allow-home-root`.


---

## 2026-12-25 — Pass #2 Adversarial QA Remediation (`B-P2-1`..`B-P2-5`, `v0.2.4`)

- **New module `src/path_guard.rs` (`PathGuard`, 482 exec LOC):** Centralized pure-`std` symlink and Windows `FILE_ATTRIBUTE_REPARSE_POINT` ancestor/leaf validation, NTFS trailing-dot/space `.git`/`.sigillum` rejection, ADS (`:` outside drive prefix) and Windows reserved DOS device name (`CON`, `CONIN$`, `CONOUT$`, `CLOCK$`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`) rejection, `store_dir` validation, MCP `corpus_dir` confinement inside `project_root`, and hardened `promote --dest` containment.
- **`B-P2-1 [P0]` (`src/path_guard.rs`, `src/corpus.rs`, `src/mcp.rs`, `src/adapters/cargo_fuzz.rs`):** Rejected symlinks & Windows reparse points on ancestors & leaf across `load_reproducers`, `load_seed_dir`, `promote` source reads, `save_reproducer`, `inspect`, `StoreLock::acquire`, `atomic_write`, `write_to_store`, and `cargo_fuzz::harvest_artifacts`; confined MCP `bilanx_run` `corpus_dir` strictly inside `project_root` with `ErrorClass::PolicyDenied` on escapes/symlinks/protected dirs/ADS/DOS devices.
- **`B-P2-2 [P1]` (`src/path_guard.rs`, `src/corpus.rs`):** Rejected `.git`/`.sigillum` (NTFS trailing-dot/space normalized, case-insensitive), ADS, Windows device namespaces, and Windows reserved DOS device names in `promote --dest` (and reproducer IDs).
- **`B-P2-3 [P1]` (`src/path_guard.rs`, `src/corpus.rs`, `src/ready.rs`, `src/cli.rs`, `src/mcp.rs`, `src/dual_runner.rs`, `src/adapters/`):** Validated `store_dir` everywhere via `RegressionCorpus::resolve_store_dir_checked` / `validate_store` and rejected caller-supplied `store_dir` on mutating MCP tools (`bilanx_run`, `bilanx_fuzz`) with `ErrorClass::PolicyDenied`.
- **`B-P2-4 [P1]` (`src/receipt.rs`, `src/dual_runner.rs`, `src/adapters/proptest.rs`, `src/adapters/cargo_fuzz.rs`):** Scaled git provenance timeout to `60 s` (`DEFAULT_GIT_PROVENANCE_TIMEOUT_MS = 60_000`) with deadline plumbing across `run_git` calls and failed closed (`status: "fail"`, `is_pass() == false`, exit `1`) whenever a git repository fails to produce `git_tree` while keeping plain non-git directories working (`NOT_RUN`).
- **`B-P2-5 [P2]` (`src/bin/bilanx-mcp.rs`):** Strictly matched `bilanx-mcp` CLI args (`[]`, `["--read-only"]`, `["-h"|"--help"]`, `["-V"|"--version"]`) and exited `2` with stderr diagnostic on unknown/extra arguments before entering `serve_stdio`.
- Added Pass #2 regression suites (`tests/qa_pass2_regressions.rs` for `B-P2-1`..`B-P2-4`, `tests/conventions_and_mcp.rs` for `B-P2-5`, unit tests in `src/path_guard.rs`) and `wiki-local/versions/v0.2.4.md`; kept every non-velum `.rs` file strictly `<500` exec LOC (`max = 487`) and `src/velum/` untouched (`velum embed-check src/velum` OK `0.3.2`).


---

## 2026-12-25 — Embedded Velum v0.3.3 Sync (`v0.2.5`)

- Synced all 14 verbatim leaf modules in `src/velum/` from `Velum v0.3.3` (`Velum/src/velum_core/`, full release stamp `3e027c8e87e9caad14e156edaa6f2f470a9f35d603499c5d41481748ba1df4a7`), updating `fence.rs` (JSON-safe `stored_data` neutralization + exported `defang_stored_data`/`defang_prompt_sentinels`) and `root.rs` (exported `is_windows_device_path`), and pinning `Velum v0.3.3` SHA-256 digests in `tests/velum_copy.rs`.
- Verified `velum embed-check src/velum` (`OK (release=0.3.3 kind=subset files=15 stamp=9e025bb18829bba205608457dcdc0732add1490d42fa110e641fb6d45179d585)`), `fmt`, `clippy -D warnings`, `cargo test --locked -j 2 -- --test-threads=4` (**76/76 PASS**), release build & `cargo install --path . --locked --force -j 2` SHA-256 parity (`bilanx.exe` `F2C79A7A...`, `bilanx-mcp.exe` `DF6D7070...`).


---

## 2026-12-25 — Combined Suite #1 `C1-RT-4` Trusted Git Execution & Env Scrubbing (`v0.2.6`)

- **New module `src/git_exec.rs` (`TrustedGit`, `<500` exec LOC, `#![forbid(unsafe_code)]`):** Resolves the OS `git` binary strictly from fixed trusted system locations (non-reparse/non-symlink `Program Files\Git\...` on Windows; root-owned non-group/world-writable `/usr/bin/git`.. on Unix — never consulting `PATH` or `.cmd`/`.bat` shims), executes through `velum::os_tools::run_with_deadline` (`Command::env_clear()`, scrubbing every `GIT_*` variable case-insensitively), pins `PATH` to trusted OS directories, sets `GIT_CONFIG_NOSYSTEM=1` and `GIT_CONFIG_GLOBAL=NUL`/`/dev/null`, and prepends `-c core.fsmonitor=false`.
- **Migrated callers (`src/receipt.rs`, `src/adapters/mod.rs`):** Routed `stamp_git_provenance_with_timeout`, `run_git`, and `AdapterProbe::probe_git` exclusively through `TrustedGit` (removing all bare `"git"` invocations and `probe_binary("git")`).
- **Regression & gate verification (`tests/c1_git_scrub.rs`):** Proved `GIT_CONFIG_COUNT=1` -> `core.fsmonitor` (uppercase & lowercase), `GIT_CONFIG_GLOBAL`, repo-local `.git/config` `core.fsmonitor`, and poisoned `PATH` `git.cmd`/`.bat` never execute during `bilanx run` or `bilanx ready`. Verified `velum embed-check src/velum` OK (`0.3.3` subset 15 files `9e025bb1...`), `fmt`, `clippy -D warnings`, `cargo test --locked -j 2 -- --test-threads=4` (**77/77 PASS**), and installed SHA-256 parity (`bilanx.exe` `9245C6DE...`, `bilanx-mcp.exe` `E333920A...`).


---

## 2026-12-25 — Embedded Velum v0.3.4 Sync (`v0.2.7`)

- Synced all 14 verbatim leaf modules in `src/velum/` from `Velum v0.3.4` (`Velum/src/velum_core/`, full release stamp `9d050961c80b5cee0ff9c37189ae74aa6f7b52d2edee09a1914b59099a01a73c`), updating `compact.rs` (`C1-E2E-1` proportional recursive compaction), `fence.rs` (`C1-RT-11` automatic prompt-sentinel defanging inside JSON-safe `fence_stored_data`), and `root.rs` (`C1-RT-14`/`C1-CB-2` unconditional Windows drive-relative and OS system-root rejection), and pinning `Velum v0.3.4` SHA-256 digests in `tests/velum_copy.rs`.
- Updated `src/velum/mod.rs` header comment, `COMPLETE_PROJECT_DOCUMENTATION.md`, `wiki-local/index.md`, `wiki-local/libraries-internal.md`, and `wiki-local/versions/v0.2.7.md`, preserving strictly 3 root `.md` / 0 `.txt`, `#![forbid(unsafe_code)]`, `Cargo.lock` == 1 package, `0` TODOs, and `<500` exec LOC across every non-velum `.rs` file (`max = 487`).
- Verified `velum embed-check src/velum` (`OK (release=0.3.4 kind=subset files=15 stamp=9cb2eddbbe4fbfa628c73089e3cae0c1702f0c9b04cb513b61b07e8598fdd5dd)`), `fmt`, `clippy -D warnings`, `cargo test --locked -j 2 -- --test-threads=4` (**75/75 PASS**), release build & `cargo install --path . --locked --force -j 2` SHA-256 parity (`bilanx.exe` `19FC7C69...`, `bilanx-mcp.exe` `039FB23D...`).


---

## 2026-12-25 — Combined Suite #2 `C2-E2E-1` Windows `core.autocrlf` Preservation (`v0.2.8`)

- **Pure-Rust Windows `core.autocrlf` preservation (`src/git_exec.rs`, `src/receipt.rs`):** Added `TrustedGit::parse_core_autocrlf`, `TrustedGit::local_repo_sets_autocrlf` (resolving linked worktree `.git` file `gitdir:` + `commondir` and `config.worktree`), `TrustedGit::system_autocrlf_from_git_bin` (walking up from trusted `git.exe`, refusing symlinks and NTFS reparse points on every path component, bounded `<= 256 KiB`), and `TrustedGit::run_in_repo`. When `GIT_CONFIG_NOSYSTEM=1` is active on Windows and local `.git/config` does not explicitly set `autocrlf` under `[core]`, `TrustedGit` passes `-c core.autocrlf=<val>` (`true`/`false`/`input`) alongside `-c core.fsmonitor=false` while preserving full `GIT_*` scrubbing and zero-unsafe guarantees (`#![forbid(unsafe_code)]`).
- **Migrated provenance stamping (`src/receipt.rs`):** Routed `run_git` through `TrustedGit::run_in_repo` so `bilanx run` emits exact `HEAD^{tree}` on standard Git-for-Windows CRLF clean checkouts even after mtime touches and inside linked worktrees, while honoring local `core.autocrlf=false` overrides.
- **Regression suite & docs (`tests/c2_regressions.rs`, `wiki-local/versions/v0.2.8.md`):** Added targeted `C2-E2E-1` regression tests covering INI parsing, junction/symlink refusal on `etc`, CRLF clean checkout + mtime touches, linked worktrees, local `core.autocrlf=false` overrides, and `GIT_CONFIG_COUNT` `core.fsmonitor` non-execution; preserved strictly 3 root `.md` / 0 `.txt`, `Cargo.lock` == 1 package, `0` TODOs, `<500` exec LOC across every non-velum `.rs` file (`max = 487`), and embedded `Velum v0.3.4` untouched.


---

## 2026-12-25 — Embedded Velum v0.3.5 Sync (`v0.2.9`)

- Synced all 15 verbatim leaf modules in `src/velum/` from `Velum v0.3.5` (`Velum/src/velum_core/`, full release stamp `07557f3db76bd8a1350d23b5189cfbb3136a6f2e07a838efa382ddf31ba08db1`), adding `os_tools_resolve.rs` (`C2-RT-12` pure-`std` `#![forbid(unsafe_code)]` trusted resolution for `ssh-keygen`, `git`, `taskkill.exe`, and suite siblings rejecting `.cmd`/`.bat`/`.com` wrappers), updating `os_tools.rs`, and updating `mcp.rs`/`mcp_dispatch.rs` (`C2-CB-1` bounded `8 KiB` prefix retention on oversized `>4 MiB` JSON-RPC lines echoing primitive top-level `"id"` in `-32600`).
- Declared `pub mod os_tools_resolve;` in `src/velum/mod.rs`, updated `tests/velum_copy.rs` pinned LF-normalized SHA-256 digests to `Velum v0.3.5`, and refreshed `COMPLETE_PROJECT_DOCUMENTATION.md`, `wiki-local/index.md`, `wiki-local/libraries-internal.md`, and `wiki-local/versions/v0.2.9.md`, preserving strictly 3 root `.md` / 0 `.txt`, `#![forbid(unsafe_code)]`, `Cargo.lock` == 1 package, `0` TODOs, and `<500` exec LOC across every non-velum `.rs` file (`max = 487`).
- Verified `velum embed-check src/velum` (`OK (release=0.3.5 kind=subset files=16 stamp=8f7c6b9244b5cd34af49e9bf2d7918cd45f75a15e0ca6f70845e387f883c0756)`), `cargo fmt --check`, `cargo clippy --locked --all-targets -j 2 -- -D warnings`, `cargo test --locked -j 2 -- --test-threads=4` (**77/77 PASS**), and release build + `cargo install --path . --locked --force -j 2` SHA-256 parity (`bilanx.exe` `9B261102133F8DE83ECE178F3CF2AE7F54C2A0C1E252E0CE9A579BE1BDC25E5E`, `bilanx-mcp.exe` `3F021E36378C66DB677EB11B751F2F8BDC962EA355A8CAB1E333D8B806CD79C4`).


---

## 2026-12-25 — Meta-Adversarial Review #2 `MR2-S-7` 19-Dotdir `git_tree` Exclusions (`v0.2.10`)

- **`MR2-S-7` [P1] (`src/receipt.rs`):** Added ephemeral `core.excludesFile` in `TempGitIndex` excluding all 19 shared suite tool-state dotdirs (`.adsertio`, `.atlas`, `.bilanx`, `.certum`, `.chisel`, `.coordinationhub`, `.fabrica`, `.legatus`, `.libellus`, `.limes`, `.mem-harness`, `.praxis`, `.probatio`, `.relatum`, `.sigillum`, `.stele-context`, `.trammel`, `.vigil`, `.wikifier`) from untracked working-tree staging (`git -c core.excludesFile=<exclude> add -A`), replacing `:(exclude).bilanx` so clean repos with sibling tool stores always produce `git_tree == HEAD^{tree}` (never a deleted ghost tree OID) without colliding with `.git/info/exclude` and with zero `.git/index` or `.git/objects/` mutation.
- Added `tests/mr2_regressions.rs` (**1/1 PASS**) and updated `COMPLETE_PROJECT_DOCUMENTATION.md` + `wiki-local/` (`index.md`, `libraries-internal.md`, `funcs-adapters-and-servers.md`, `versions/v0.2.10.md`), preserving strictly 3 root `.md` / 0 `.txt`, `#![forbid(unsafe_code)]`, `Cargo.lock` == 1 package, `0` TODOs, `<500` exec LOC across every non-velum `.rs` file (`max=487`), and embedded `src/velum/` untouched (`stamp=8f7c6b9244b5cd34af49e9bf2d7918cd45f75a15e0ca6f70845e387f883c0756`).
- Verified `velum embed-check src/velum`, `cargo fmt --check`, `cargo clippy --locked --all-targets -j 2 -- -D warnings`, `cargo test --locked -j 2 -- --test-threads=4` (**78/78 PASS**), and release build + `cargo install --path . --locked --force -j 2` SHA-256 parity (`bilanx.exe` `F2990FAF29E60511F205C0191A97EBA4340B6DC24D78A604A917B074C6FE8789`, `bilanx-mcp.exe` `8C7E530326C6F709DF8B23C44C22C02F1B148DF45D6884F6899476E91324B10C`).


---

## 2026-12-26 — Formal MSRV Declaration (`v0.2.11`)

- **`Cargo.toml`:** Added `rust-version = "1.83"` under `[package]` so `Bilanx` formally declares the same 1.83 MSRV as `rust-toolchain.toml`, CI, and all four Phase 5 sibling tools (`Certum`, `Limes`, `Fabrica`, `Legatus`).
- Verified `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` all pass cleanly.
