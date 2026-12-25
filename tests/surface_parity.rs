//! Public commands, checkout version and built-in remediation contracts.
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

fn stdout(program: &str, args: &[&str]) -> String {
    let result = Command::new(program).args(args).output().unwrap();
    assert!(result.status.success(), "{result:?}");
    String::from_utf8(result.stdout).unwrap()
}

const XPD: &str = env!("CARGO_BIN_EXE_xpd");

#[test]
fn documented_commands_match_help() {
    let help = stdout(XPD, &["--help"]);
    let command = regex::Regex::new(r"(?m)^  ([a-z][a-z0-9-]+)\s+").unwrap();
    let commands: BTreeSet<_> = command
        .captures_iter(&help)
        .map(|c| c[1].to_owned())
        .filter(|name| name != "help")
        .collect();
    let docs: BTreeSet<_> = fs::read_dir("website/reference/commands")
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "md"))
        .map(|path| path.file_stem().unwrap().to_str().unwrap().to_owned())
        .filter(|name| name != "README")
        .collect();
    assert_eq!(commands, docs);
}

#[test]
fn version_identifies_checkout() {
    if Path::new(".git").exists() {
        let sha = stdout("git", &["rev-parse", "--short=8", "HEAD"]);
        let version = stdout(XPD, &["--version"]);
        assert!(version.contains(sha.trim()), "{version} missing {sha}");
    }
}

#[test]
fn catalog_remediations_match_fixes() {
    let mut checks = BTreeSet::new();
    for entry in fs::read_dir("rules").unwrap() {
        let dir = entry.unwrap().path();
        let path = dir.join("pack.yml");
        if path.is_file() {
            let name = dir.file_name().unwrap().to_str().unwrap();
            let manifest = fs::read_to_string(path).unwrap();
            for id in manifest
                .lines()
                .filter_map(|line| line.strip_prefix("  - id: "))
            {
                checks.insert(format!("{name}/{id}"));
            }
        }
    }
    let catalog: Vec<Value> =
        serde_json::from_str(&stdout(XPD, &["catalog", "--builtin", "--format", "json"])).unwrap();
    assert!(!catalog.is_empty());
    for rule in catalog {
        let id = format!(
            "{}/{}",
            rule["package"].as_str().unwrap(),
            rule["rule"].as_str().unwrap()
        );
        let fix = rule.get("fix").expect("catalog fix field");
        let valid = match rule["remediation"].as_str() {
            Some("safe" | "unsafe") => *fix == rule["remediation"],
            Some("plan") => fix.is_null(),
            Some("none") => fix.is_null() && checks.contains(&id),
            _ => false,
        };
        assert!(valid, "{id}: inconsistent fix and remediation: {rule}");
        let engine = rule["engine"].as_str();
        assert!(
            engine == Some("compiled") || engine == Some("native") || checks.contains(&id),
            "{id}: a bundled rule must run without ast-grep: {rule}"
        );
    }
}
