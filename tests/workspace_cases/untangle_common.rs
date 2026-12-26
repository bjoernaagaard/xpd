use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

pub(crate) fn write_files(root: &Path, files: &[(&str, &str)]) {
    for &(rel, content) in files {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent directories");
        }
        fs::write(&path, content).expect("write fixture file");
    }
}

pub(crate) fn run_check(root: &Path, args: &[&str], virtual_env: Option<&Path>) -> Vec<Value> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_xpd"));
    command
        .current_dir(root)
        .env("XPD_NO_CACHE", "1")
        .env_remove("VIRTUAL_ENV");
    if let Some(venv) = virtual_env {
        command.env("VIRTUAL_ENV", venv);
    }
    let output = command
        .arg("check")
        .args(args)
        .args(["--rule", "untangle", "--format", "json"])
        .output()
        .expect("run xpd check");
    assert!(
        output.status.code() != Some(2),
        "xpd check failed with exit 2: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let parsed: Value = serde_json::from_slice(&output.stdout).expect("parse xpd JSON report");
    parsed["issues"]
        .as_array()
        .expect("issues array in JSON report")
        .clone()
}

pub(crate) fn rule_hits(issues: &[Value], rule: &str) -> Vec<(String, u64)> {
    let mut hits: Vec<(String, u64)> = issues
        .iter()
        .filter(|i| i["package"].as_str() == Some("untangle") && i["rule"].as_str() == Some(rule))
        .map(|i| {
            (
                i["file"]
                    .as_str()
                    .unwrap_or_default()
                    .replace('\\', "/")
                    .trim_start_matches("./")
                    .to_owned(),
                i["line"].as_u64().unwrap_or(0),
            )
        })
        .collect();
    hits.sort();
    hits
}
