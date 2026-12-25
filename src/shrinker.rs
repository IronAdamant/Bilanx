//! Bounded `ddmin` delta-debugging shrinker for minimal divergence reproducers.
//!
//! First-principles design: a failing counterexample is only actionable when
//! stripped to the smallest input that still triggers the exact same divergence
//! signature. To guarantee termination even against non-deterministic or slow
//! target binaries, every predicate probe is guarded by:
//! 1. a hard evaluation step cap (`max_steps`),
//! 2. a hard wall-clock timeout (`timeout`), and
//! 3. a SHA-256 visited set (`BTreeSet<[u8; 32]>`) eliminating cycles and retries.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use crate::velum::crypto::sha256;

/// Default maximum number of predicate evaluations performed during shrinking.
pub const DEFAULT_MAX_SHRINK_STEPS: usize = 256;

/// Default wall-clock budget for shrinking a single divergence (10 seconds).
pub const DEFAULT_SHRINK_TIMEOUT_MS: u64 = 10_000;

/// Result returned after bounded delta-debugging reduction finishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShrinkOutcome {
    pub minimized: Vec<u8>,
    pub original_bytes: usize,
    pub minimized_bytes: usize,
    pub steps: usize,
    pub capped: bool,
}

/// Bounded delta-debugging shrinker reducing failing byte payloads safely.
#[derive(Debug, Clone, Copy)]
pub struct DeltaShrinker {
    max_steps: usize,
    timeout: Duration,
}

impl Default for DeltaShrinker {
    fn default() -> Self {
        Self {
            max_steps: DEFAULT_MAX_SHRINK_STEPS,
            timeout: Duration::from_millis(DEFAULT_SHRINK_TIMEOUT_MS),
        }
    }
}

impl DeltaShrinker {
    /// Creates a shrinker bounded by `max_steps` evaluations and `timeout` wall time.
    pub fn new(max_steps: usize, timeout: Duration) -> Self {
        Self { max_steps, timeout }
    }

    /// Reduces `initial` while `predicate(candidate)` remains `true`.
    ///
    /// Never exceeds `self.max_steps` calls to `predicate` and exits promptly once
    /// `self.timeout` elapses, returning the smallest confirmed reproducer seen.
    pub fn shrink<F>(&self, initial: &[u8], mut predicate: F) -> ShrinkOutcome
    where
        F: FnMut(&[u8]) -> bool,
    {
        let original_bytes = initial.len();
        let mut current = initial.to_vec();
        if current.is_empty() || self.max_steps == 0 || self.timeout.is_zero() {
            return ShrinkOutcome {
                minimized_bytes: current.len(),
                minimized: current,
                original_bytes,
                steps: 0,
                capped: self.max_steps == 0 || self.timeout.is_zero(),
            };
        }

        let mut visited: BTreeSet<[u8; 32]> = BTreeSet::new();
        visited.insert(sha256(&current));
        let start = Instant::now();
        let mut steps = 0usize;
        let mut capped = false;

        // Fast check: empty input often reproduces trivial crash/exit divergences.
        match probe(
            b"",
            &mut predicate,
            &mut visited,
            &mut steps,
            &mut capped,
            self.max_steps,
            start,
            self.timeout,
        ) {
            Some(true) => {
                return ShrinkOutcome {
                    minimized: Vec::new(),
                    original_bytes,
                    minimized_bytes: 0,
                    steps,
                    capped,
                };
            }
            None => {
                return ShrinkOutcome {
                    minimized_bytes: current.len(),
                    minimized: current,
                    original_bytes,
                    steps,
                    capped: true,
                };
            }
            Some(false) => {}
        }

        // Phase 1: line-level ddmin for multi-line text / JSON inputs.
        if current.contains(&b'\n') {
            shrink_lines(
                &mut current,
                &mut predicate,
                &mut visited,
                &mut steps,
                &mut capped,
                self.max_steps,
                start,
                self.timeout,
            );
        }

        // Phase 2: byte-chunk Zeller ddmin.
        if !capped && current.len() >= 2 {
            shrink_byte_chunks(
                &mut current,
                &mut predicate,
                &mut visited,
                &mut steps,
                &mut capped,
                self.max_steps,
                start,
                self.timeout,
            );
        }

        // Phase 3: canonicalize remaining bytes toward simpler byte values.
        if !capped && !current.is_empty() && current.len() <= 32 {
            simplify_bytes(
                &mut current,
                &mut predicate,
                &mut visited,
                &mut steps,
                &mut capped,
                self.max_steps,
                start,
                self.timeout,
            );
        }

        ShrinkOutcome {
            minimized_bytes: current.len(),
            minimized: current,
            original_bytes,
            steps,
            capped,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn probe<F>(
    candidate: &[u8],
    predicate: &mut F,
    visited: &mut BTreeSet<[u8; 32]>,
    steps: &mut usize,
    capped: &mut bool,
    max_steps: usize,
    start: Instant,
    timeout: Duration,
) -> Option<bool>
where
    F: FnMut(&[u8]) -> bool,
{
    if *steps >= max_steps || start.elapsed() >= timeout {
        *capped = true;
        return None;
    }
    let digest = sha256(candidate);
    if !visited.insert(digest) {
        return Some(false);
    }
    *steps += 1;
    Some(predicate(candidate))
}

#[allow(clippy::too_many_arguments)]
fn shrink_lines<F>(
    current: &mut Vec<u8>,
    predicate: &mut F,
    visited: &mut BTreeSet<[u8; 32]>,
    steps: &mut usize,
    capped: &mut bool,
    max_steps: usize,
    start: Instant,
    timeout: Duration,
) where
    F: FnMut(&[u8]) -> bool,
{
    let mut lines = split_preserve_newlines(current);
    let mut n = 2usize;
    while lines.len() >= 2 && !*capped {
        let mut reduced = false;
        let chunk_ranges = partition_ranges(lines.len(), n);
        for &(lo, hi) in &chunk_ranges {
            let mut cand = Vec::new();
            for (i, line) in lines.iter().enumerate() {
                if i < lo || i >= hi {
                    cand.extend_from_slice(line);
                }
            }
            match probe(
                &cand, predicate, visited, steps, capped, max_steps, start, timeout,
            ) {
                Some(true) => {
                    *current = cand;
                    lines = split_preserve_newlines(current);
                    n = (n.saturating_sub(1)).max(2).min(lines.len().max(2));
                    reduced = true;
                    break;
                }
                Some(false) => {}
                None => return,
            }
        }
        if !reduced {
            if n >= lines.len() {
                break;
            }
            n = (n * 2).min(lines.len());
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn shrink_byte_chunks<F>(
    current: &mut Vec<u8>,
    predicate: &mut F,
    visited: &mut BTreeSet<[u8; 32]>,
    steps: &mut usize,
    capped: &mut bool,
    max_steps: usize,
    start: Instant,
    timeout: Duration,
) where
    F: FnMut(&[u8]) -> bool,
{
    let mut n = 2usize;
    while current.len() >= 2 && !*capped {
        let ranges = partition_ranges(current.len(), n);
        let mut reduced = false;

        // First try keeping each individual chunk alone (fast logarithmic drop).
        for &(lo, hi) in &ranges {
            let cand = current[lo..hi].to_vec();
            match probe(
                &cand, predicate, visited, steps, capped, max_steps, start, timeout,
            ) {
                Some(true) => {
                    *current = cand;
                    n = 2;
                    reduced = true;
                    break;
                }
                Some(false) => {}
                None => return,
            }
        }
        if reduced {
            continue;
        }

        // Next try deleting each chunk (complements).
        for &(lo, hi) in &ranges {
            let mut cand = Vec::with_capacity(current.len() - (hi - lo));
            cand.extend_from_slice(&current[..lo]);
            cand.extend_from_slice(&current[hi..]);
            match probe(
                &cand, predicate, visited, steps, capped, max_steps, start, timeout,
            ) {
                Some(true) => {
                    *current = cand;
                    n = n.saturating_sub(1).max(2);
                    reduced = true;
                    break;
                }
                Some(false) => {}
                None => return,
            }
        }

        if !reduced {
            if n >= current.len() {
                break;
            }
            n = (n * 2).min(current.len());
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn simplify_bytes<F>(
    current: &mut [u8],
    predicate: &mut F,
    visited: &mut BTreeSet<[u8; 32]>,
    steps: &mut usize,
    capped: &mut bool,
    max_steps: usize,
    start: Instant,
    timeout: Duration,
) where
    F: FnMut(&[u8]) -> bool,
{
    const SIMPLER: &[u8] = &[0x00, b'0', b'a'];
    for idx in 0..current.len() {
        let orig = current[idx];
        for &target in SIMPLER {
            if target >= orig {
                continue;
            }
            let mut cand = current.to_vec();
            cand[idx] = target;
            match probe(
                &cand, predicate, visited, steps, capped, max_steps, start, timeout,
            ) {
                Some(true) => {
                    current[idx] = target;
                    break;
                }
                Some(false) => {}
                None => return,
            }
        }
    }
}

fn split_preserve_newlines(data: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for (i, &b) in data.iter().enumerate() {
        if b == b'\n' {
            out.push(&data[start..=i]);
            start = i + 1;
        }
    }
    if start < data.len() {
        out.push(&data[start..]);
    }
    out
}

fn partition_ranges(len: usize, parts: usize) -> Vec<(usize, usize)> {
    let k = parts.max(2).min(len);
    let mut ranges = Vec::with_capacity(k);
    let base = len / k;
    let rem = len % k;
    let mut start = 0usize;
    for i in 0..k {
        let size = base + usize::from(i < rem);
        if size > 0 {
            ranges.push((start, start + size));
            start += size;
        }
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrinks_single_magic_byte_in_large_payload() {
        let mut payload = vec![b'x'; 256];
        payload[137] = 0x42;
        let shrinker = DeltaShrinker::new(256, Duration::from_secs(5));
        let res = shrinker.shrink(&payload, |inp| inp.contains(&0x42));
        assert_eq!(res.minimized, vec![0x42]);
        assert!(!res.capped);
        assert!(res.steps < 64, "steps={}", res.steps);
    }

    #[test]
    fn honors_step_cap_on_worst_case_predicate() {
        let payload = vec![b'z'; 512];
        let shrinker = DeltaShrinker::new(15, Duration::from_secs(5));
        let res = shrinker.shrink(&payload, |inp| inp.len() >= 200);
        assert!(res.steps <= 15);
        assert!(res.capped);
    }
}
