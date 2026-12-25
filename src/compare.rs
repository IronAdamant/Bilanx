//! Explicit equivalence comparison for dual-binary differential testing.
//!
//! First-principles model: two binaries executed on the same input are equivalent
//! only when they agree on termination (neither hangs), exit status, coarse stderr
//! error class, and stdout under the caller's chosen comparison semantics (`bytes`,
//! `text-lf`, or `canonical-json`). Binary outputs are never assumed to be UTF-8.

use crate::velum::crypto::hex_encode;
use crate::velum::json::JsonValue;

/// Explicit stdout comparison semantics selected via `--compare`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompareMode {
    /// Exact byte-for-byte stdout equality (safe for arbitrary binary protocols).
    Bytes,
    /// Normalizes Windows CRLF (`\r\n`) to LF (`\n`) before byte comparison.
    TextLf,
    /// Parses both stdout streams as RFC 8259 JSON and compares sorted canonical trees.
    CanonicalJson,
}

impl CompareMode {
    /// Parses a CLI or MCP mode string (`bytes`, `text-lf`, `canonical-json`).
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "bytes" => Ok(CompareMode::Bytes),
            "text-lf" => Ok(CompareMode::TextLf),
            "canonical-json" => Ok(CompareMode::CanonicalJson),
            other => Err(format!(
                "invalid compare mode '{other}' (expected bytes | text-lf | canonical-json)"
            )),
        }
    }

    /// Canonical wire representation of this comparison mode.
    pub fn as_str(self) -> &'static str {
        match self {
            CompareMode::Bytes => "bytes",
            CompareMode::TextLf => "text-lf",
            CompareMode::CanonicalJson => "canonical-json",
        }
    }
}

/// Captured process output from running either the reference or target binary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionOutput {
    pub exit_code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub timed_out: bool,
}

/// Structured divergence details returned when reference and target disagree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DivergenceDetail {
    pub kind: String,
    pub ref_exit_code: i32,
    pub target_exit_code: i32,
    pub diff_summary: String,
}

impl DivergenceDetail {
    /// Stable equivalence-class signature preserved during delta-debugging shrinking.
    pub fn signature(&self) -> String {
        format!(
            "{}:{}:{}",
            self.kind, self.ref_exit_code, self.target_exit_code
        )
    }
}

/// Result of comparing a reference run against a target run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComparisonOutcome {
    Match,
    Diverged(DivergenceDetail),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StderrClass {
    Empty,
    Panic,
    NonEmpty,
}

impl StderrClass {
    fn as_str(self) -> &'static str {
        match self {
            StderrClass::Empty => "empty",
            StderrClass::Panic => "panic",
            StderrClass::NonEmpty => "non_empty",
        }
    }
}

/// Compares reference and target process outputs under an explicit [`CompareMode`].
#[derive(Debug, Clone, Copy)]
pub struct OutputComparator {
    mode: CompareMode,
}

impl OutputComparator {
    /// Constructs a comparator with the requested equivalence semantics.
    pub fn new(mode: CompareMode) -> Self {
        Self { mode }
    }

    /// Returns the configured [`CompareMode`].
    pub fn mode(&self) -> CompareMode {
        self.mode
    }

    /// Compares `reference` and `target` outputs for timeout, exit code, stderr
    /// class parity, and stdout equivalence under `self.mode`.
    pub fn compare(
        &self,
        reference: &ExecutionOutput,
        target: &ExecutionOutput,
    ) -> ComparisonOutcome {
        if let Some(div) = check_timeout(reference, target) {
            return ComparisonOutcome::Diverged(div);
        }
        if reference.exit_code != target.exit_code {
            return ComparisonOutcome::Diverged(DivergenceDetail {
                kind: "exit_code".to_string(),
                ref_exit_code: reference.exit_code,
                target_exit_code: target.exit_code,
                diff_summary: format_exit_diff(reference, target),
            });
        }
        let ref_err = classify_stderr(&reference.stderr);
        let tgt_err = classify_stderr(&target.stderr);
        if ref_err != tgt_err {
            return ComparisonOutcome::Diverged(DivergenceDetail {
                kind: format!("stderr_{}_vs_{}", ref_err.as_str(), tgt_err.as_str()),
                ref_exit_code: reference.exit_code,
                target_exit_code: target.exit_code,
                diff_summary: format!(
                    "stderr class mismatch: ref={} ({}), target={} ({})",
                    ref_err.as_str(),
                    safe_preview(&reference.stderr, 48),
                    tgt_err.as_str(),
                    safe_preview(&target.stderr, 48)
                ),
            });
        }
        match self.mode {
            CompareMode::Bytes => compare_bytes(reference, target),
            CompareMode::TextLf => compare_text_lf(reference, target),
            CompareMode::CanonicalJson => compare_canonical_json(reference, target),
        }
    }
}

fn check_timeout(
    reference: &ExecutionOutput,
    target: &ExecutionOutput,
) -> Option<DivergenceDetail> {
    if !reference.timed_out && !target.timed_out {
        return None;
    }
    let (kind, summary) = match (reference.timed_out, target.timed_out) {
        (false, true) => (
            "target_timeout",
            format!(
                "ref exited {} ({} bytes); target timed out",
                reference.exit_code,
                reference.stdout.len()
            ),
        ),
        (true, false) => (
            "ref_timeout",
            format!(
                "ref timed out; target exited {} ({} bytes)",
                target.exit_code,
                target.stdout.len()
            ),
        ),
        (true, true) => (
            "both_timeout",
            "both reference and target timed out".to_string(),
        ),
        (false, false) => return None,
    };
    Some(DivergenceDetail {
        kind: kind.to_string(),
        ref_exit_code: reference.exit_code,
        target_exit_code: target.exit_code,
        diff_summary: summary,
    })
}

fn format_exit_diff(reference: &ExecutionOutput, target: &ExecutionOutput) -> String {
    let tgt_hint = if target.stderr.is_empty() {
        String::new()
    } else {
        format!(" [target stderr: {}]", safe_preview(&target.stderr, 64))
    };
    let ref_hint = if reference.stderr.is_empty() {
        String::new()
    } else {
        format!(" [ref stderr: {}]", safe_preview(&reference.stderr, 64))
    };
    format!(
        "ref exited {} ({} bytes){}; target exited {} ({} bytes){}",
        reference.exit_code,
        reference.stdout.len(),
        ref_hint,
        target.exit_code,
        target.stdout.len(),
        tgt_hint
    )
}

fn classify_stderr(stderr: &[u8]) -> StderrClass {
    let has_non_ws = stderr.iter().any(|b| !b.is_ascii_whitespace());
    if !has_non_ws {
        return StderrClass::Empty;
    }
    let lower = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    for needle in [
        "panicked at",
        "panic:",
        "thread '",
        "assertion failed",
        "stack overflow",
        "underflow",
        "overflow",
        "sigsegv",
        "segmentation fault",
        "abort",
    ] {
        if lower.contains(needle) {
            return StderrClass::Panic;
        }
    }
    StderrClass::NonEmpty
}

fn compare_bytes(reference: &ExecutionOutput, target: &ExecutionOutput) -> ComparisonOutcome {
    if reference.stdout == target.stdout {
        return ComparisonOutcome::Match;
    }
    let off = first_diff_offset(&reference.stdout, &target.stdout);
    let ref_hex = hex_window(&reference.stdout, off, 12);
    let tgt_hex = hex_window(&target.stdout, off, 12);
    ComparisonOutcome::Diverged(DivergenceDetail {
        kind: "stdout_bytes".to_string(),
        ref_exit_code: reference.exit_code,
        target_exit_code: target.exit_code,
        diff_summary: format!(
            "stdout bytes differ at offset {off} (ref {}B, target {}B): ref=[{ref_hex}] target=[{tgt_hex}]",
            reference.stdout.len(),
            target.stdout.len()
        ),
    })
}

fn normalize_lf(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'\r' && input.get(i + 1) == Some(&b'\n') {
            i += 1;
            continue;
        }
        out.push(input[i]);
        i += 1;
    }
    out
}

fn compare_text_lf(reference: &ExecutionOutput, target: &ExecutionOutput) -> ComparisonOutcome {
    let ref_norm = normalize_lf(&reference.stdout);
    let tgt_norm = normalize_lf(&target.stdout);
    if ref_norm == tgt_norm {
        return ComparisonOutcome::Match;
    }
    let off = first_diff_offset(&ref_norm, &tgt_norm);
    let line = ref_norm[..off.min(ref_norm.len())]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
        + 1;
    ComparisonOutcome::Diverged(DivergenceDetail {
        kind: "stdout_text_lf".to_string(),
        ref_exit_code: reference.exit_code,
        target_exit_code: target.exit_code,
        diff_summary: format!(
            "stdout text-lf differs at line {line} byte {off} (ref {}B, target {}B): ref={} target={}",
            ref_norm.len(),
            tgt_norm.len(),
            safe_preview(&ref_norm[off.min(ref_norm.len())..], 32),
            safe_preview(&tgt_norm[off.min(tgt_norm.len())..], 32)
        ),
    })
}

fn compare_canonical_json(
    reference: &ExecutionOutput,
    target: &ExecutionOutput,
) -> ComparisonOutcome {
    let ref_empty = reference.stdout.iter().all(u8::is_ascii_whitespace);
    let tgt_empty = target.stdout.iter().all(u8::is_ascii_whitespace);
    if ref_empty && tgt_empty {
        return ComparisonOutcome::Match;
    }
    let ref_parsed = parse_json_bytes(&reference.stdout);
    let tgt_parsed = parse_json_bytes(&target.stdout);
    match (ref_parsed, tgt_parsed) {
        (Ok(rv), Ok(tv)) => {
            let ref_canon = canonicalize_json(rv).to_json_string();
            let tgt_canon = canonicalize_json(tv).to_json_string();
            if ref_canon == tgt_canon {
                ComparisonOutcome::Match
            } else {
                let off = first_diff_offset(ref_canon.as_bytes(), tgt_canon.as_bytes());
                ComparisonOutcome::Diverged(DivergenceDetail {
                    kind: "stdout_json".to_string(),
                    ref_exit_code: reference.exit_code,
                    target_exit_code: target.exit_code,
                    diff_summary: format!(
                        "canonical JSON differs at byte {off}: ref={} target={}",
                        safe_preview(ref_canon.as_bytes(), 48),
                        safe_preview(tgt_canon.as_bytes(), 48)
                    ),
                })
            }
        }
        (Ok(_), Err(e)) => ComparisonOutcome::Diverged(DivergenceDetail {
            kind: "json_parse_target".to_string(),
            ref_exit_code: reference.exit_code,
            target_exit_code: target.exit_code,
            diff_summary: format!("ref emitted valid JSON; target emitted invalid JSON ({e})"),
        }),
        (Err(e), Ok(_)) => ComparisonOutcome::Diverged(DivergenceDetail {
            kind: "json_parse_ref".to_string(),
            ref_exit_code: reference.exit_code,
            target_exit_code: target.exit_code,
            diff_summary: format!("ref emitted invalid JSON ({e}); target emitted valid JSON"),
        }),
        (Err(re), Err(te)) => {
            if reference.stdout == target.stdout {
                ComparisonOutcome::Match
            } else {
                ComparisonOutcome::Diverged(DivergenceDetail {
                    kind: "json_invalid_diff".to_string(),
                    ref_exit_code: reference.exit_code,
                    target_exit_code: target.exit_code,
                    diff_summary: format!(
                        "both emitted differing invalid JSON: ref=({re}) target=({te})"
                    ),
                })
            }
        }
    }
}

fn parse_json_bytes(raw: &[u8]) -> Result<JsonValue, String> {
    let text = std::str::from_utf8(raw).map_err(|e| format!("invalid UTF-8: {e}"))?;
    JsonValue::parse(text).map_err(|e| e.to_string())
}

fn canonicalize_json(val: JsonValue) -> JsonValue {
    match val {
        JsonValue::Float(f) if f == 0.0 => JsonValue::Float(0.0),
        JsonValue::Array(items) => {
            JsonValue::Array(items.into_iter().map(canonicalize_json).collect())
        }
        JsonValue::Object(entries) => {
            let mut sorted: Vec<(String, JsonValue)> = entries
                .into_iter()
                .map(|(k, v)| (k, canonicalize_json(v)))
                .collect();
            sorted.sort_by(|a, b| a.0.cmp(&b.0));
            JsonValue::Object(sorted)
        }
        other => other,
    }
}

fn first_diff_offset(a: &[u8], b: &[u8]) -> usize {
    let min_len = a.len().min(b.len());
    for i in 0..min_len {
        if a[i] != b[i] {
            return i;
        }
    }
    min_len
}

fn hex_window(data: &[u8], center: usize, radius: usize) -> String {
    if data.is_empty() {
        return "<empty>".to_string();
    }
    let start = center.saturating_sub(radius / 2).min(data.len());
    let end = (start + radius).min(data.len());
    hex_encode(&data[start..end])
}

/// Formats arbitrary bytes into a bounded, ASCII-safe preview string without panicking
/// on invalid UTF-8 or injecting control characters.
pub fn safe_preview(data: &[u8], max_bytes: usize) -> String {
    if data.is_empty() {
        return "<empty>".to_string();
    }
    let slice = &data[..data.len().min(max_bytes)];
    match std::str::from_utf8(slice) {
        Ok(s) => {
            let mut escaped = String::with_capacity(slice.len() + 2);
            escaped.push('"');
            for ch in s.chars() {
                match ch {
                    '\n' => escaped.push_str("\\n"),
                    '\r' => escaped.push_str("\\r"),
                    '\t' => escaped.push_str("\\t"),
                    c if c.is_control() => escaped.push_str(&format!("\\x{:02x}", c as u32)),
                    c => escaped.push(c),
                }
            }
            if data.len() > max_bytes {
                escaped.push_str("...");
            }
            escaped.push('"');
            escaped
        }
        Err(_) => {
            let suffix = if data.len() > max_bytes { "..." } else { "" };
            format!("0x{}{suffix}", hex_encode(slice))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok_out(stdout: &[u8]) -> ExecutionOutput {
        ExecutionOutput {
            exit_code: 0,
            stdout: stdout.to_vec(),
            stderr: Vec::new(),
            timed_out: false,
        }
    }

    #[test]
    fn canonical_json_ignores_key_order_and_whitespace() {
        let cmp = OutputComparator::new(CompareMode::CanonicalJson);
        let a = ok_out(br#"{"b": [1, 2], "a": {"y": true, "x": null}}"#);
        let b = ok_out(b"{\n  \"a\": {\"x\":null,\"y\":true},\n  \"b\": [1,2]\n}\n");
        assert_eq!(cmp.compare(&a, &b), ComparisonOutcome::Match);
    }

    #[test]
    fn text_lf_normalizes_crlf() {
        let cmp = OutputComparator::new(CompareMode::TextLf);
        let a = ok_out(b"line1\r\nline2\r\n");
        let b = ok_out(b"line1\nline2\n");
        assert_eq!(cmp.compare(&a, &b), ComparisonOutcome::Match);
    }

    #[test]
    fn bytes_mode_handles_non_utf8_safely() {
        let cmp = OutputComparator::new(CompareMode::Bytes);
        let a = ok_out(&[0xff, 0xfe, 0x00, 0x41]);
        let b = ok_out(&[0xff, 0xfe, 0x01, 0x41]);
        match cmp.compare(&a, &b) {
            ComparisonOutcome::Diverged(d) => {
                assert_eq!(d.kind, "stdout_bytes");
                assert!(d.diff_summary.contains("offset 2"), "{}", d.diff_summary);
            }
            ComparisonOutcome::Match => panic!("expected divergence"),
        }
    }
}
