//! Mechanical enforcement of zero external dependencies, `#![forbid(unsafe_code)]`,
//! and zero unresolved TODO markers across Bilanx.

use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn cargo_toml_has_zero_external_dependencies() {
    let raw = fs::read_to_string(repo_root().join("Cargo.toml")).expect("read Cargo.toml");
    let mut active_dep_section: Option<&str> = None;

    for raw_line in raw.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let section = &line[1..line.len() - 1];
            active_dep_section = if matches!(
                section,
                "dependencies" | "dev-dependencies" | "build-dependencies"
            ) || section.ends_with(".dependencies")
                || section.ends_with(".dev-dependencies")
                || section.ends_with(".build-dependencies")
            {
                Some(section)
            } else {
                None
            };
            continue;
        }
        if let Some(sec) = active_dep_section {
            panic!("forbidden external dependency in [{sec}]: {line}");
        }
    }
}

#[test]
fn cargo_lock_contains_strictly_one_package() {
    let raw = fs::read_to_string(repo_root().join("Cargo.lock")).expect("read Cargo.lock");
    let pkg_count = raw.lines().filter(|l| l.trim() == "[[package]]").count();
    assert_eq!(
        pkg_count, 1,
        "Cargo.lock must contain strictly 1 package (bilanx)"
    );
    assert!(raw.contains("name = \"bilanx\""));
}

#[test]
fn crate_roots_forbid_unsafe_and_sources_have_no_todos() {
    let root = repo_root();
    for rel in ["src/lib.rs", "src/main.rs", "src/bin/bilanx-mcp.rs"] {
        let content = fs::read_to_string(root.join(rel)).expect("read crate root");
        assert!(
            content.contains("#![forbid(unsafe_code)]"),
            "{rel} must declare #![forbid(unsafe_code)]"
        );
    }

    let mut rs_files = Vec::new();
    collect_rs_files(&root.join("src"), &mut rs_files);
    for path in rs_files {
        if path.components().any(|c| c.as_os_str() == "velum") {
            continue;
        }
        let content = fs::read_to_string(&path).expect("read src file");
        for (idx, line) in content.lines().enumerate() {
            assert!(
                !line.contains("// TODO") && !line.contains("todo!("),
                "unresolved TODO in {} line {}",
                path.display(),
                idx + 1
            );
        }
    }
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("read dir") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}
