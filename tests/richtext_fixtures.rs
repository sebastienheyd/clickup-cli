//! Conformance of the rich text conversion with clickup-mcp: the expected files
//! are generated from its TypeScript code (see tests/fixtures/generate).

use clickup_cli::richtext::from_quill::from_quill;
use clickup_cli::richtext::to_quill::to_quill;
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

fn fixtures(dir: &str, ext: &str) -> Vec<(String, PathBuf)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/richtext").join(dir);
    let mut cases: Vec<(String, PathBuf)> = fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter_map(|p| {
            let name = p.file_name()?.to_str()?.to_string();
            let stem = name.strip_suffix(ext)?;
            (!stem.contains('.')).then(|| (stem.to_string(), p.clone()))
        })
        .collect();
    cases.sort();
    assert!(!cases.is_empty(), "no fixtures in {}", root.display());
    cases
}

#[test]
fn write_fixtures_match_mcp() {
    let mut failures = Vec::new();
    for (name, path) in fixtures("write", ".md") {
        let markdown = fs::read_to_string(&path).unwrap();
        let expected: Value =
            serde_json::from_str(&fs::read_to_string(path.with_extension("expected.json")).unwrap()).unwrap();
        let actual = Value::Array(to_quill(&markdown, &HashMap::new()).unwrap());
        if actual != expected {
            failures.push(format!(
                "case {name}\n  expected: {}\n  actual:   {}",
                serde_json::to_string(&expected).unwrap(),
                serde_json::to_string(&actual).unwrap()
            ));
        }
    }
    assert!(failures.is_empty(), "{} case(s) differ:\n{}", failures.len(), failures.join("\n"));
}

fn no_members(_: &str) -> Option<String> {
    None
}

#[test]
fn read_fixtures_match_mcp() {
    let mut failures = Vec::new();
    for (name, path) in fixtures("read", ".json") {
        let items: Vec<Value> = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        let expected = fs::read_to_string(path.with_extension("expected.md")).unwrap();
        let actual = from_quill(&items, &no_members);
        if actual != expected {
            failures.push(format!("case {name}\n--- expected\n{expected}\n--- actual\n{actual}"));
        }
    }
    assert!(failures.is_empty(), "{} case(s) differ:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn roundtrip_fixtures_match_mcp() {
    let mut failures = Vec::new();
    for (name, path) in fixtures("write", ".md") {
        let markdown = fs::read_to_string(&path).unwrap();
        let expected = fs::read_to_string(path.with_extension("roundtrip.md")).unwrap();
        let actual = from_quill(&to_quill(&markdown, &HashMap::new()).unwrap(), &no_members);
        if actual != expected {
            failures.push(format!("case {name}\n--- expected\n{expected}\n--- actual\n{actual}"));
        }
    }
    assert!(failures.is_empty(), "{} case(s) differ:\n{}", failures.len(), failures.join("\n"));
}
