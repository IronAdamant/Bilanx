//! Cryptographic SHA-256 verification of the embedded `Velum v0.3.5` core subset
//! in `src/velum/` against the frozen hashes in `Velum/conformance/core-stamps.txt`.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use bilanx::velum::crypto::sha256_hex;

/// Pinned Velum v0.3.5 per-file normalized SHA-256 digests.
const VELUM_V0_3_5_HASHES: &[(&str, &str)] = &[
    (
        "compact.rs",
        "f921bdfe8708f3e95f95b5a8bdba7826728ecf39a0a60de7ac1661aedf40e82e",
    ),
    (
        "crypto.rs",
        "2a776531d786a0f01cc657cc6020f3a1a9c5aa1c97a8e419c0086e1bf50cebfd",
    ),
    (
        "fence.rs",
        "9e4c2ab32c2667f655f986a4ed04cc69516010ecded46063db5dc40496082715",
    ),
    (
        "health.rs",
        "77e2f54b859266d7f2dec6a0576b89588ba65de3236a8052f1c736e8336158cf",
    ),
    (
        "json.rs",
        "4e130db194726393f9d8ff383b94ba596b7052b6535a1e75c4088bc22fd7c0be",
    ),
    (
        "json_parse.rs",
        "c514d82dc0007cb31761d68683a041f3c139bb2e2612b581a46e8d6a56d3e989",
    ),
    (
        "mcp.rs",
        "edf27dc8792d28e65390a7d0ae106caa66c6399cc6b53d558cece5b8628d77b0",
    ),
    (
        "mcp_dispatch.rs",
        "3c1a7d92ba5d5a87b291ce5d864b64ffc54f0732cd52f0295089310b2dfa0df6",
    ),
    (
        "os_tools.rs",
        "2c36b5c2de4167ea50912b65154d74ec8eb0e1c90dda782388fb7800e29f9da4",
    ),
    (
        "os_tools_resolve.rs",
        "12e28d3522c061fa0d64aa8473f1a86494cfb031bbb03a140e097baab824aa77",
    ),
    (
        "root.rs",
        "dfdad08d597fc9a9f80e6bab7831c61f90e4560ecbc3dee182372dff03dd8a7e",
    ),
    (
        "stamp.rs",
        "ba9ebcf492419381b73f6507bf029915f8c47984eaaf0e8bc5d28bfcd9b5ec65",
    ),
    (
        "unicode.rs",
        "d1898f8403b8d3fa9f1ea9cc049f61f86ee99dd29e8d52d1f62d1c5c5049e815",
    ),
    (
        "unicode_nfkc.rs",
        "bbbab19ecbabc908fa1a14d63a732968b9b41740872dec8015cdf70bf0330060",
    ),
    (
        "unicode_tables.rs",
        "77d6c0e0b3ec48f219a4e5c9398e09ee5c5d21e24052bc5adeafb2e722f3738e",
    ),
];

fn normalize_crlf(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

#[test]
fn embedded_velum_v0_3_5_subset_matches_pinned_hashes() {
    let velum_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("velum");

    let mut expected_files: BTreeSet<String> = VELUM_V0_3_5_HASHES
        .iter()
        .map(|(f, _)| (*f).to_string())
        .collect();
    expected_files.insert("mod.rs".to_string());

    let mut actual_files = BTreeSet::new();
    for entry in fs::read_dir(&velum_dir).expect("read src/velum") {
        let path = entry.expect("dir entry").path();
        if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("rs") {
            let name = path.file_name().unwrap().to_str().unwrap().to_string();
            actual_files.insert(name);
        }
    }
    assert_eq!(
        actual_files, expected_files,
        "src/velum/ file list drifted from Velum v0.3.5 subset"
    );

    for &(file, expected_hash) in VELUM_V0_3_5_HASHES {
        let bytes = fs::read(velum_dir.join(file)).expect("read embedded velum file");
        let actual = sha256_hex(&normalize_crlf(&bytes));
        assert_eq!(
            actual, expected_hash,
            "src/velum/{file} was modified relative to Velum v0.3.5"
        );
    }

    let mod_rs = fs::read_to_string(velum_dir.join("mod.rs")).expect("read src/velum/mod.rs");
    for &(file, _) in VELUM_V0_3_5_HASHES {
        let stem = file.strip_suffix(".rs").unwrap();
        assert!(
            mod_rs.contains(&format!("pub mod {stem};")),
            "src/velum/mod.rs missing `pub mod {stem};`"
        );
    }
}
