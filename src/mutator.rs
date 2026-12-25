//! Deterministic pure-`std` PRNG (`SplitMix64` + `xoshiro256**`) and input
//! generator/mutator for byte protocols, UTF-8 text CLIs, JSON payloads, and corpora.
//!
//! First-principles design: every differential campaign must be 100% reproducible
//! from its logged 64-bit `seed`. Seeding `xoshiro256**` through `SplitMix64`
//! ensures even degenerate seeds (`0`, `1`) expand into a well-mixed non-zero state.

use crate::velum::crypto::id_bytes;
use crate::velum::json::JsonValue;

/// Hard cap on generated or mutated input size so campaigns stay memory-bounded.
pub const MAX_GENERATED_BYTES: usize = 4096;

/// Input generation strategy selected via `--generator`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeneratorMode {
    /// Raw arbitrary bytes (including NUL, high bytes, and invalid UTF-8).
    Bytes,
    /// Valid UTF-8 text (ASCII, boundary integers, CRLF/LF, BOM, multi-byte emoji/CJK).
    Utf8,
    /// Structured JSON values plus occasional malformed nesting edge cases.
    Json,
    /// Mutates supplied corpus files (falling back to byte edge cases when empty).
    Corpus,
}

impl GeneratorMode {
    /// Parses a CLI or MCP generator string (`bytes`, `utf8`, `json`, `corpus`).
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "bytes" => Ok(GeneratorMode::Bytes),
            "utf8" => Ok(GeneratorMode::Utf8),
            "json" => Ok(GeneratorMode::Json),
            "corpus" => Ok(GeneratorMode::Corpus),
            other => Err(format!(
                "invalid generator '{other}' (expected bytes | utf8 | json | corpus)"
            )),
        }
    }

    /// Canonical wire representation of this generator mode.
    pub fn as_str(self) -> &'static str {
        match self {
            GeneratorMode::Bytes => "bytes",
            GeneratorMode::Utf8 => "utf8",
            GeneratorMode::Json => "json",
            GeneratorMode::Corpus => "corpus",
        }
    }
}

const INTERESTING_BYTES: &[u8] = &[
    0x00, 0x01, 0x02, 0x09, 0x0a, 0x0d, 0x20, 0x22, 0x27, 0x2d, 0x30, 0x5c, 0x7b, 0x7d, 0x7f, 0x80,
    0xc0, 0xfe, 0xff,
];

const BOUNDARY_NUMBERS: &[&str] = &[
    "0",
    "1",
    "-1",
    "127",
    "128",
    "255",
    "256",
    "65535",
    "2147483647",
    "-2147483648",
    "4294967295",
    "9223372036854775807",
    "-9223372036854775808",
    "18446744073709551615",
];

const BYTE_EDGE_CASES: &[&[u8]] = &[
    b"",
    b"\x00",
    b"\x01",
    b"\x7f",
    b"\x80",
    b"\xfe",
    b"\xff",
    b"\x00\x01\x7f\x80\xfe\xff",
    b"\xff\xfe\xfd",
    b"\r\n",
    b"\n",
    b"0",
    b"-1",
    b"4294967295",
    b"18446744073709551615",
];

const UTF8_EDGE_CASES: &[&str] = &[
    "",
    "\n",
    "\r\n",
    "0",
    "-1",
    "4294967295",
    "18446744073709551615",
    "hello\r\nworld\n",
    "\u{FEFF}bom-prefix\n",
    "crab-🦀-世界\n",
    "   \t  \r\n",
];

const JSON_EDGE_CASES: &[&str] = &[
    "null",
    "true",
    "false",
    "0",
    "-1",
    "9223372036854775807",
    "-9223372036854775808",
    "{}",
    "[]",
    r#"{"a":1,"b":2}"#,
    r#"{"b":2,"a":1}"#,
    r#"[0,1,-1,null,true,""]"#,
    r#"{"nested":{"arr":[1,2,3],"s":"a\nb\tc"}}"#,
    "{",
    "[1,]",
    "",
];

/// Deterministic `SplitMix64`-seeded `xoshiro256**` generator and mutator.
#[derive(Debug, Clone)]
pub struct InputMutator {
    state: [u64; 4],
    mode: GeneratorMode,
    seeds: Vec<Vec<u8>>,
    case_index: u64,
}

impl InputMutator {
    /// Generates a fresh non-zero seed in `1..=i64::MAX` when `--seed` is omitted
    /// so every auto-generated seed round-trips losslessly through JSON receipts.
    pub fn generate_default_seed() -> u64 {
        let raw = id_bytes(8);
        let mut arr = [0u8; 8];
        arr.copy_from_slice(&raw[..8]);
        let val = u64::from_le_bytes(arr) & (i64::MAX as u64);
        if val == 0 {
            0x51a7_9f23_c0de_b1a5
        } else {
            val
        }
    }

    /// Initializes the mutator deterministically from `seed`, `mode`, and optional `seeds`.
    pub fn new(seed: u64, mode: GeneratorMode, corpus_seeds: Vec<Vec<u8>>) -> Self {
        let mut sm = seed;
        let s0 = splitmix64(&mut sm);
        let s1 = splitmix64(&mut sm);
        let s2 = splitmix64(&mut sm);
        let s3 = splitmix64(&mut sm);
        Self {
            state: [s0, s1, s2, s3],
            mode,
            seeds: corpus_seeds,
            case_index: 0,
        }
    }

    /// Advances the `xoshiro256**` PRNG and returns the next pseudo-random `u64`.
    pub fn next_u64(&mut self) -> u64 {
        let result = self.state[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = self.state[1] << 17;
        self.state[2] ^= self.state[0];
        self.state[3] ^= self.state[1];
        self.state[1] ^= self.state[2];
        self.state[0] ^= self.state[3];
        self.state[2] ^= t;
        self.state[3] = self.state[3].rotate_left(45);
        result
    }

    /// Returns a uniform-ish index in `0..upper` (returns `0` when `upper == 0`).
    fn next_usize(&mut self, upper: usize) -> usize {
        if upper <= 1 {
            return 0;
        }
        (self.next_u64() as usize) % upper
    }

    /// Produces the next deterministic input case for the active [`GeneratorMode`].
    pub fn next_input(&mut self) -> Vec<u8> {
        let idx = self.case_index as usize;
        self.case_index = self.case_index.wrapping_add(1);

        // Emit supplied corpus entries verbatim first before mutating.
        if idx < self.seeds.len() {
            let mut copy = self.seeds[idx].clone();
            copy.truncate(MAX_GENERATED_BYTES);
            return copy;
        }
        let rel = idx - self.seeds.len();

        match self.mode {
            GeneratorMode::Bytes => self.next_bytes_case(rel),
            GeneratorMode::Utf8 => self.next_utf8_case(rel),
            GeneratorMode::Json => self.next_json_case(rel),
            GeneratorMode::Corpus => self.next_corpus_case(rel),
        }
    }

    fn next_bytes_case(&mut self, rel: usize) -> Vec<u8> {
        if rel < BYTE_EDGE_CASES.len() {
            return BYTE_EDGE_CASES[rel].to_vec();
        }
        if !self.seeds.is_empty() && (self.next_u64() & 1) == 0 {
            let pick = self.next_usize(self.seeds.len());
            let base = self.seeds[pick].clone();
            return self.mutate_bytes(&base);
        }
        if (self.next_u64() % 3) == 0 {
            let pick = self.next_usize(BYTE_EDGE_CASES.len());
            return self.mutate_bytes(BYTE_EDGE_CASES[pick]);
        }
        self.random_bytes_payload()
    }

    fn next_utf8_case(&mut self, rel: usize) -> Vec<u8> {
        if rel < UTF8_EDGE_CASES.len() {
            return UTF8_EDGE_CASES[rel].as_bytes().to_vec();
        }
        let lines = 1 + self.next_usize(6);
        let mut out = String::new();
        for i in 0..lines {
            if i > 0 {
                out.push_str(if (self.next_u64() & 1) == 0 {
                    "\n"
                } else {
                    "\r\n"
                });
            }
            match self.next_usize(4) {
                0 => {
                    let n = self.next_usize(BOUNDARY_NUMBERS.len());
                    out.push_str(BOUNDARY_NUMBERS[n]);
                }
                1 => {
                    let len = self.next_usize(24);
                    for _ in 0..len {
                        let c = (0x20 + (self.next_u64() % 95) as u8) as char;
                        out.push(c);
                    }
                }
                2 => {
                    const SAMPLES: &[&str] = &["alpha", "βeta", "世界", "🦀", "edge_case", "null"];
                    out.push_str(SAMPLES[self.next_usize(SAMPLES.len())]);
                }
                _ => {
                    out.push_str(&format!(
                        "k{}={}",
                        self.next_u64() % 16,
                        self.next_u64() % 999
                    ));
                }
            }
        }
        out.into_bytes()
    }

    fn next_json_case(&mut self, rel: usize) -> Vec<u8> {
        if rel < JSON_EDGE_CASES.len() {
            return JSON_EDGE_CASES[rel].as_bytes().to_vec();
        }
        // 1 in 6 cases intentionally mutates serialized JSON to probe parser edge cases.
        let val = self.random_json_value(0);
        let raw = val.to_json_string().into_bytes();
        if (self.next_u64() % 6) == 0 {
            self.mutate_bytes(&raw)
        } else {
            raw
        }
    }

    fn next_corpus_case(&mut self, rel: usize) -> Vec<u8> {
        if !self.seeds.is_empty() {
            let pick = self.next_usize(self.seeds.len());
            let base = self.seeds[pick].clone();
            return self.mutate_bytes(&base);
        }
        self.next_bytes_case(rel)
    }

    fn random_bytes_payload(&mut self) -> Vec<u8> {
        let len = 1 + self.next_usize(96);
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            if (self.next_u64() % 5) == 0 {
                let b = INTERESTING_BYTES[self.next_usize(INTERESTING_BYTES.len())];
                out.push(b);
            } else {
                out.push((self.next_u64() & 0xff) as u8);
            }
        }
        out
    }

    fn random_json_value(&mut self, depth: usize) -> JsonValue {
        let kind = if depth >= 3 {
            self.next_usize(4)
        } else {
            self.next_usize(6)
        };
        match kind {
            0 => JsonValue::Null,
            1 => JsonValue::Bool((self.next_u64() & 1) == 0),
            2 => {
                let choice = self.next_usize(6);
                let n = match choice {
                    0 => 0,
                    1 => 1,
                    2 => -1,
                    3 => i64::MAX,
                    4 => i64::MIN,
                    _ => (self.next_u64() as i64) % 10_000,
                };
                JsonValue::Int(n)
            }
            3 => {
                const STRINGS: &[&str] = &["", "a", "hello\nworld", "🦀", "0", "-1", "key\"quote"];
                JsonValue::Str(STRINGS[self.next_usize(STRINGS.len())].to_string())
            }
            4 => {
                let count = self.next_usize(5);
                let mut arr = Vec::with_capacity(count);
                for _ in 0..count {
                    arr.push(self.random_json_value(depth + 1));
                }
                JsonValue::Array(arr)
            }
            _ => {
                const KEYS: &[&str] = &["a", "b", "z", "id", "val", "flag", "nested"];
                let count = self.next_usize(5);
                let mut entries = Vec::with_capacity(count);
                for _ in 0..count {
                    let k = KEYS[self.next_usize(KEYS.len())];
                    let v = self.random_json_value(depth + 1);
                    entries.push((k, v));
                }
                JsonValue::object(entries)
            }
        }
    }

    /// Applies 1 to 3 deterministic byte-level mutations to `base`.
    pub fn mutate_bytes(&mut self, base: &[u8]) -> Vec<u8> {
        let mut buf = base.to_vec();
        let rounds = 1 + self.next_usize(3);
        for _ in 0..rounds {
            let op = self.next_usize(6);
            match op {
                0 if !buf.is_empty() => {
                    // Single bit flip.
                    let idx = self.next_usize(buf.len());
                    let bit = 1u8 << (self.next_u64() % 8);
                    buf[idx] ^= bit;
                }
                1 if !buf.is_empty() => {
                    // Replace with an interesting boundary byte.
                    let idx = self.next_usize(buf.len());
                    let b = INTERESTING_BYTES[self.next_usize(INTERESTING_BYTES.len())];
                    buf[idx] = b;
                }
                2 if buf.len() < MAX_GENERATED_BYTES => {
                    // Insert an interesting byte or boundary integer string.
                    let idx = self.next_usize(buf.len() + 1);
                    if (self.next_u64() & 1) == 0 {
                        let b = INTERESTING_BYTES[self.next_usize(INTERESTING_BYTES.len())];
                        buf.insert(idx, b);
                    } else {
                        let num = BOUNDARY_NUMBERS[self.next_usize(BOUNDARY_NUMBERS.len())];
                        let tail = buf.split_off(idx);
                        buf.extend_from_slice(num.as_bytes());
                        buf.extend_from_slice(&tail);
                    }
                }
                3 if !buf.is_empty() => {
                    // Delete a small slice.
                    let start = self.next_usize(buf.len());
                    let del = (1 + self.next_usize(8)).min(buf.len() - start);
                    buf.drain(start..start + del);
                }
                4 if !buf.is_empty() && buf.len() < MAX_GENERATED_BYTES => {
                    // Duplicate a short slice.
                    let start = self.next_usize(buf.len());
                    let span = (1 + self.next_usize(12)).min(buf.len() - start);
                    let chunk = buf[start..start + span].to_vec();
                    let ins = self.next_usize(buf.len() + 1);
                    let tail = buf.split_off(ins);
                    buf.extend_from_slice(&chunk);
                    buf.extend_from_slice(&tail);
                }
                _ => {
                    // Arithmetic delta or append byte.
                    if buf.is_empty() {
                        buf.push((self.next_u64() & 0xff) as u8);
                    } else {
                        let idx = self.next_usize(buf.len());
                        let delta = 1u8 + (self.next_u64() % 16) as u8;
                        buf[idx] = if (self.next_u64() & 1) == 0 {
                            buf[idx].wrapping_add(delta)
                        } else {
                            buf[idx].wrapping_sub(delta)
                        };
                    }
                }
            }
            if buf.len() > MAX_GENERATED_BYTES {
                buf.truncate(MAX_GENERATED_BYTES);
            }
        }
        buf
    }
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_seeds_produce_identical_sequences() {
        let mut a = InputMutator::new(42, GeneratorMode::Bytes, Vec::new());
        let mut b = InputMutator::new(42, GeneratorMode::Bytes, Vec::new());
        for _ in 0..64 {
            assert_eq!(a.next_input(), b.next_input());
        }
    }

    #[test]
    fn utf8_generator_always_emits_valid_utf8() {
        let mut m = InputMutator::new(99, GeneratorMode::Utf8, Vec::new());
        for _ in 0..80 {
            let bytes = m.next_input();
            assert!(std::str::from_utf8(&bytes).is_ok());
        }
    }

    #[test]
    fn default_seed_fits_losslessly_in_i64() {
        for _ in 0..64 {
            let s = InputMutator::generate_default_seed();
            assert!(s >= 1 && s <= i64::MAX as u64, "seed out of range: {s}");
        }
    }
}
