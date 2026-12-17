//! Compare every marked Python comment with the CLI's diagnostic multiset.
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

use ast_grep_core::tree_sitter::LanguageExt as _;
use ast_grep_language::SupportLang;
use serde_json::Value;

#[test]
fn sample_marks_match_diagnostics() {
    let mut delta = BTreeMap::new();
    for entry in ignore::WalkBuilder::new("samples")
        .standard_filters(false)
        .build()
    {
        let entry = entry.unwrap();
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "py") {
            continue;
        }
        let source = fs::read_to_string(path).unwrap();
        let tree = SupportLang::Python.ast_grep(&source);
        for node in tree.root().dfs().filter(|n| n.kind() == "comment") {
            let text = node.text();
            if let Some(mark) = text.strip_prefix("# xpd:") {
                for rule in mark.split(',') {
                    let key = (
                        path.to_owned(),
                        node.start_pos().line() + 1,
                        rule.trim().to_owned(),
                    );
                    *delta.entry(key).or_insert(0) -= 1;
                }
            }
        }
    }
    let output = Command::new(env!("CARGO_BIN_EXE_xpd"))
        .args(["check", "samples", "--format", "json"])
        .output()
        .unwrap();
    assert!(matches!(output.status.code(), Some(0 | 1)), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    for issue in report["issues"].as_array().unwrap() {
        let path = Path::new(issue["file"].as_str().unwrap());
        let pack = issue["package"].as_str().unwrap_or_default();
        if path == Path::new("samples/bad.py")
            || (matches!(pack, "optimize" | "harden" | "untangle")
                && path.iter().nth(1).is_none_or(|dir| dir != pack))
        {
            continue;
        }
        let line: usize = serde_json::from_value(issue["line"].clone()).unwrap();
        let key = (
            path.to_owned(),
            line,
            issue["rule"].as_str().unwrap().to_owned(),
        );
        *delta.entry(key).or_insert(0) += 1;
    }
    delta.retain(|_, count| *count != 0);
    assert!(
        delta.is_empty(),
        "missing (+) or extra (-) # xpd: marks: {delta:#?}"
    );
}
