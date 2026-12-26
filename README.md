# Bilanx

[![CI](https://github.com/IronAdamant/Bilanx/actions/workflows/ci.yml/badge.svg)](https://github.com/IronAdamant/Bilanx/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

**Put two versions of a program side by side, throw thousands of generated inputs at both, and pinpoint a small case where they disagree.**

> **Want the deep technical details or using this with an AI coding tool?** Jump straight to [AGENTS.md](AGENTS.md) for exact command flags, security guarantees, schemas, and integration specs.

---

## In Plain English

Suppose you rewrite a slow tool to make it faster, or replace an older piece of software with a new version. How do you know the new version still behaves *identically* to the old one on weird edge cases you never thought to test by hand?

**Bilanx** (*Latin for "two-pan balance scale"*) answers that question automatically.

Think of Bilanx as a **tireless side-by-side tester**:

- **Works with any two runnable programs:** Pair an old release or simple prototype with your new fast version—written in Rust, Python, Go, C++, or any mix of languages—and Bilanx feeds the exact same generated inputs to both.
- **Shrinks messy failures down to a much smaller case:** When it catches a disagreement on a large input, Bilanx trims it down step by step to a much smaller case that still triggers the bug (often just 1 or 2 bytes, depending on the bug's minimum trigger). *(Default random byte inputs are 1–96 bytes; pass a seed corpus with `--corpus-dir` when testing bugs that need large or rare inputs.)*
- **Remembers every bug it ever found:** Failing examples are saved automatically outside your Git history so after you fix the bug, one quick command replays every past failure in milliseconds to make sure none come back.
- **Compares outputs the way your program actually works:** Match exact bytes for binary formats, ignore Windows vs. macOS/Linux line-ending differences for text, or compare JSON by meaning regardless of key order.
- **Never fakes a pass:** If zero tests actually ran, Bilanx fails loudly instead of reporting green.

---

## How to Use It (Plain-English Guide)

Bilanx works **completely on its own** from your terminal—no AI tools or external services needed. (If you *do* use [Mem-Harness](https://github.com/IronAdamant/Mem-Harness) with AI coding assistants, Bilanx integrates automatically.)

### 1. Install It

You only need [Rust](https://www.rust-lang.org/tools/install) (version `1.83` or newer). Bilanx uses zero third-party packages:

```sh
git clone https://github.com/IronAdamant/Bilanx
cd Bilanx
cargo install --path . --locked
```

This installs `bilanx` (for terminal use) and `bilanx-mcp` (for connecting to AI coding assistants).

### 2. Check What Is Ready

Run this inside a project folder to see saved regression status and whether optional helpers (like `git` or `cargo-fuzz`) are installed:

```sh
bilanx ready --json
```

### 3. Everyday Commands

- **Compare a reference program against your new binary** across 10,000 repeatable inputs (`--seed` makes the exact same run reproducible anytime):
  ```sh
  bilanx run --ref-cmd ./ref_tool --target-cmd ./new_tool --compare bytes --cases 10000 --seed 42 --json
  ```
  *(Swap `--compare bytes` for `--compare text-lf` for text output or `--compare canonical-json` for JSON output.)*
- **Replay every previously saved bug** after making a fix:
  ```sh
  bilanx replay --ref-cmd ./ref_tool --target-cmd ./new_tool --compare bytes --json
  ```
- **Copy one shrunk failing case into your permanent test folder** (only when you explicitly ask):
  ```sh
  bilanx promote --id div-001 --dest tests/corpus --json
  ```
- **Run existing Rust property tests with a fixed seed** or run a **time-boxed fuzz check** (if `cargo-fuzz` is installed):
  ```sh
  bilanx proptest --seed 42 --json
  bilanx fuzz --target decode_frame --max-seconds 30 --max-runs 50000 --json
  ```

### Built to Stay Safe and Predictable

- **Keeps your repository clean:** Raw test inputs and reports are stored outside your tracked code unless you explicitly run `bilanx promote`, and checking your project never touches your Git history or staged files.
- **Stops runaway programs cleanly:** Every test run has a strict time limit and shuts down hung child processes automatically.
- **Zero outside dependencies:** Written purely with Rust's safe built-in standard library, verified automatically on Linux, macOS, and Windows.

---

## Curious for More?

- **[AGENTS.md](AGENTS.md)** — Full technical reference for AI coding agents and curious engineers (every CLI flag, read-only and read-write MCP server modes, exit codes, shrinker limits, and suite integration).
- **[COMPLETE_PROJECT_DOCUMENTATION.md](COMPLETE_PROJECT_DOCUMENTATION.md)** — File-by-file inventory of the codebase.
- **[wiki-local/index.md](wiki-local/index.md)** — Architecture overview and detailed internal notes.
- **[wiki-local/spec-project.md](wiki-local/spec-project.md)** — Original engineering specification.
- **[LLM_Development.md](LLM_Development.md)** — Chronological development log.

## License

MIT — see [LICENSE](LICENSE).
