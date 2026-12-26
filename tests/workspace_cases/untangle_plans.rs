//! `untangle/unused-dependency` plans clear their finding on re-lint (AGENTS.md invariant 9).
//! `xtask verify-fixes` replays only Python-file plans, so this test applies the
//! `pyproject.toml` edit through `xpd check --apply-plan`.

use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};
use tempfile::TempDir;

const PYPROJECT: &str = "[project]
name = \"demo\"
version = \"0.1.0\"
dependencies = [
  \"editpkg>=2\",
  \"httpx>=0.29\",
]
";

fn xpd(root: &Path, args: &[&str], stdin: Option<&str>) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_xpd"))
        .current_dir(root)
        .env("XPD_NO_CACHE", "1")
        .env_remove("VIRTUAL_ENV")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run xpd");
    let mut input = child.stdin.take().expect("xpd stdin");
    if let Some(text) = stdin {
        input.write_all(text.as_bytes()).expect("write answers");
    }
    drop(input);
    child.wait_with_output().expect("wait for xpd")
}

#[test]
fn unused_dependency_plan_clears_on_relint() {
    let dir = TempDir::new().expect("create temp workspace");
    let root = dir.path();
    fs::write(root.join("pyproject.toml"), PYPROJECT).expect("write pyproject.toml");
    fs::create_dir_all(root.join("pkg")).expect("create pkg");
    fs::write(root.join("pkg/__init__.py"), "").expect("write __init__.py");
    fs::write(root.join("pkg/core.py"), "import editpkg\n").expect("write core.py");
    let site = root.join(".venv/lib/python3.13/site-packages");
    for (dist_info, name, contents) in [
        ("editpkg-2.5.5.dist-info", "top_level.txt", "editpkg\n"),
        ("httpx-0.29.0.dist-info", "RECORD", "httpx/__init__.py,,\n"),
    ] {
        fs::create_dir_all(site.join(dist_info)).expect("create dist-info");
        fs::write(site.join(dist_info).join(name), contents).expect("write dist-info file");
    }
    let rule = ["--rule", "untangle/unused-dependency"];

    let planned = xpd(
        root,
        &["check", ".", rule[0], rule[1], "--plan", "--format", "json"],
        None,
    );
    let plans: Value = serde_json::from_slice(&planned.stdout).expect("parse plan JSON");
    let plan = &plans["plans"][0];
    assert_eq!(
        plan["kind"], "remove-project-dependency",
        "unused-dependency plan boundary mismatch: expected one remove-project-dependency plan, \
         got {plans}"
    );
    let answers = json!({"answers": [{
        "plan_id": plan["plan_id"],
        "file_sha256": plan["file_sha256"],
        "params": plan["candidates"][0],
    }]});
    let applied = xpd(
        root,
        &["check", ".", rule[0], rule[1], "--apply-plan", "-"],
        Some(&answers.to_string()),
    );
    assert!(
        matches!(applied.status.code(), Some(0 | 1)),
        "unused-dependency plan boundary mismatch: --apply-plan failed: {}",
        String::from_utf8_lossy(&applied.stderr)
    );
    let edited = fs::read_to_string(root.join("pyproject.toml")).expect("read pyproject.toml");
    assert!(
        edited.contains("\"editpkg>=2\"") && !edited.contains("httpx"),
        "unused-dependency plan boundary mismatch: only the httpx line must go, got {edited:?}"
    );

    let relint = xpd(
        root,
        &["check", ".", rule[0], rule[1], "--format", "json"],
        None,
    );
    let report: Value = serde_json::from_slice(&relint.stdout).expect("parse re-lint JSON");
    assert_eq!(
        report["issues"].as_array().map(Vec::len),
        Some(0),
        "unused-dependency plan boundary mismatch: the applied plan must clear its finding, got \
         {report}"
    );
}
