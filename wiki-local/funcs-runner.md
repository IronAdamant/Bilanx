# Bilanx — Core Differential Runner Functions (`compare`, `mutator`, `shrinker`, `corpus`, `dual_runner`)

First-principles engineering reference for the core differential equivalence engine in `D:\Coding Projects\Bilanx\src\`.

---

## 1. `src/compare.rs` — `OutputComparator`

- **First-Principles Motivation:** Differential equivalence between a reference oracle and a compiled binary requires comparing four observable dimensions in strict precedence order:
  1. **Termination (`timed_out`):** Any timeout is an immediate divergence (`target_timeout`, `ref_timeout`, `both_timeout`) so hanging binaries never false-pass.
  2. **Exit Status (`exit_code`):** Exact integer equality.
  3. **Coarse Stderr Error Class (`Empty | Panic | NonEmpty`):** Catches panics/overflows/unexpected stderr output without false-positiving on minor wording differences when both binaries exit identically with normal diagnostic messages.
  4. **Stdout under explicit `CompareMode`:**
     - `bytes`: exact byte equality; reports first mismatch offset and lowercase hex window (100% safe for non-UTF-8 wire protocols).
     - `text-lf`: normalizes `\r\n` to `\n` at the byte level before comparing, eliminating cross-platform Windows/POSIX line-ending noise.
     - `canonical-json`: parses both outputs with `velum::json::JsonValue::parse`, sorts object keys lexicographically, normalizes `-0.0` to `0.0`, and compares canonical JSON strings; fails immediately if one side emits invalid JSON while the other succeeds.
- **Key APIs:** `CompareMode::parse`, `OutputComparator::compare`, `DivergenceDetail::signature`, `safe_preview`.

---

## 2. `src/mutator.rs` — `InputMutator`

- **First-Principles Motivation:** Every randomized differential campaign must be deterministically replayable from its logged 64-bit `seed`. `InputMutator` expands `seed` via `SplitMix64` into a non-zero 256-bit `xoshiro256**` PRNG state, guaranteeing identical byte/UTF-8/JSON/corpus sequences across OSes and runs.
- **Exploration Schedule:**
  1. Emits user-supplied `--corpus-dir` seeds verbatim first.
  2. Exercises curated high-leverage edge cases (`""`, `0x00`, `0x7f`, `0x80`, `0xff`, invalid UTF-8, boundary integers `0`, `-1`, `u32::MAX`, `i64::MIN`, `u64::MAX`, nested/malformed JSON, BOM/CRLF/emoji).
  3. Applies 1–3 deterministic mutations per case (bit flip, boundary-byte substitution, insertion, slice deletion, slice duplication, arithmetic delta) capped at `MAX_GENERATED_BYTES = 4096`.
- **Key APIs:** `GeneratorMode::parse`, `InputMutator::new`, `InputMutator::generate_default_seed`, `InputMutator::next_input`, `InputMutator::mutate_bytes`.

---

## 3. `src/shrinker.rs` — `DeltaShrinker`

- **First-Principles Motivation:** Raw fuzz inputs are too noisy to debug. `DeltaShrinker` executes bounded Zeller delta-debugging (`ddmin`) to produce the smallest byte sequence preserving the exact `DivergenceDetail::signature()`.
- **Guaranteed Termination Caps:**
  - `max_steps` (default `256` predicate evaluations),
  - `timeout` (default `10_000 ms` wall-clock cap), and
  - `visited: BTreeSet<[u8; 32]>` SHA-256 hash set preventing cycles and duplicate probes.
- **Reduction Phases:** empty-input fast probe -> line-level `ddmin` (if multi-line) -> byte-chunk `ddmin` (subsets then complements) -> single-byte canonical simplification (`0x00`, `'0'`, `'a'`).
- **Key APIs:** `DeltaShrinker::new`, `DeltaShrinker::shrink`.

---

## 4. `src/path_guard.rs` — `PathGuard`

- **First-Principles Motivation:** Standard `Path::is_file()` and `fs::metadata()` follow OS symlinks and Windows NTFS directory junctions (`FILE_ATTRIBUTE_REPARSE_POINT`), while NTFS strips trailing dots/spaces and routes reserved DOS device names (`CON`, `CONIN$`, `CONOUT$`, `CLOCK$`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`) and Alternate Data Streams (`:stream`). `PathGuard` validates lexical path safety (rejecting device namespaces, drive-relative paths, ADS, DOS devices, and NTFS-normalized `.git`/`.sigillum` segments) AND walks every existing ancestor + leaf via `fs::symlink_metadata` so corpus reads, seeds, stores, MCP `corpus_dir`, and `promote --dest` never follow symlinks/junctions or escape containment.
- **Key APIs:** `PathGuard::is_symlink_or_reparse`, `is_reserved_dos_device_segment`, `is_protected_repo_segment`, `check_no_symlinks_or_reparse`, `validate_store_dir`, `validate_existing_dir`, `resolve_confined_existing_dir`, `resolve_contained_dest`, `verify_post_create_contained`, `read_regular_file_no_symlinks`.

---

## 5. `src/corpus.rs` — `RegressionCorpus`

- **First-Principles Motivation:** Raw fuzz artifacts must never pollute tracked git history. `RegressionCorpus` resolves and validates store precedence (`--store-dir` -> `BILANX_STORE_DIR` -> `<project_root>/.bilanx/`) through `PathGuard::validate_store_dir`, deduplicates every reproducer by `input_sha256` (`sha256:<64-hex>`), persists `.bin` files and `reproducers/index.json` atomically via sibling temp-file rename and cross-process `StoreLock`, rejects symlinks/reparse points on ancestors and leaves in `load_reproducers`, `load_seed_dir`, and `promote`, and supports strictly CLI-only `promote` into `tests/corpus/` via `create_new(true)` with `.git`/`.sigillum`/DOS-device/ADS/symlink containment guards.
- **Read-Only Health Probe:** `RegressionCorpus::inspect()` never creates directories or files on disk.
- **Key APIs:** `RegressionCorpus::resolve_store_dir`, `resolve_store_dir_checked`, `validate_store`, `inspect`, `save_reproducer`, `load_reproducers`, `load_seed_dir`, `promote`, `atomic_write`.

---

## 6. `src/dual_runner.rs` — `DualBinaryRunner`

- **First-Principles Motivation:** Target binaries are untrusted compiled executables that may hang, emit non-UTF-8 bytes, or contain spaces/backslashes in paths. `DualBinaryRunner` tokenizes command lines with pure-`std` `split_command_argv` (zero `sh -c`/`cmd /C` shell invocation), validates the bound `RegressionCorpus` store, executes both binaries under `velum::os_tools::run_with_deadline` with OS tree-kill on hang, isolates `{input}` scratch directories cleaned unconditionally in `Drop`, shrinks divergences via `DeltaShrinker` within campaign deadlines, and enforces fail-closed `cases_executed == 0 -> FAIL` and git-provenance failure `-> FAIL` across both `run` and `replay`.
- **Key APIs:** `split_command_argv`, `DualBinaryRunner::run`, `DualBinaryRunner::replay`.
