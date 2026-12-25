//! Run checkout CLI gates against isolated projects, with real Git history and Python execution.
use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::Value;

#[path = "workspace_cases/field_cases.rs"]
mod field_cases;
#[path = "workspace_cases/optimize_fixtures.rs"]
mod optimize_fixtures;
#[path = "workspace_cases/untangle_external.rs"]
mod untangle_external;

fn write(root: &Path, name: &str, body: &str) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

fn checked(command: &mut Command) -> String {
    let out = command.output().unwrap();
    assert!(out.status.success(), "{command:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

fn commit(root: &Path) {
    for args in [
        &["init", "-q"][..],
        &["add", "-A"],
        &["commit", "-qm", "fixture", "--no-gpg-sign"],
    ] {
        checked(
            Command::new("git")
                .current_dir(root)
                .args([
                    "-c",
                    "user.name=check",
                    "-c",
                    "user.email=check@example.invalid",
                ])
                .args(args),
        );
    }
}

fn xpd(root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_xpd"));
    cmd.current_dir(root)
        .env_remove("VIRTUAL_ENV")
        .env("XDG_CONFIG_HOME", root.join(".config"));
    cmd
}

fn report(cmd: &mut Command) -> Value {
    let out = cmd.args(["--format", "json"]).output().unwrap();
    assert!(matches!(out.status.code(), Some(0 | 1)), "{cmd:?}: {out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

fn python(root: &Path, args: &[&str]) -> String {
    checked(
        Command::new("python3")
            .current_dir(root)
            .arg("-B")
            .args(args),
    )
}

fn apply(root: &Path, rule: &str, answers: &Value) -> Output {
    let mut child = xpd(root)
        .args([
            "check",
            ".",
            "--apply-plan",
            "-",
            "--rule",
            rule,
            "--format",
            "json",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(answers.to_string().as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

/// A rule of a project runs in the compiled engine when it can and in ast-grep when it cannot.
/// One suppression comment covers the matches of both.
#[test]
fn project_rules_run_in_both_engines() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "sgconfig.yml",
        "ruleDirs: [rules]\nutilDirs: [utils]\n",
    );
    write(
        root,
        "utils/quiet.yml",
        "id: quiet\nlanguage: python\nrule: { inside: { kind: with_statement, stopBy: end } }\n",
    );
    write(
        root,
        "rules/compiled.yml",
        "id: no-print\nlanguage: python\nseverity: warning\nmessage: Drop print of $A.\nrule: { all: [{ pattern: print($A) }, { not: { matches: quiet } }] }\n",
    );
    write(
        root,
        "rules/relaxed.yml",
        "id: no-length\nlanguage: python\nseverity: warning\nmessage: Drop len of $A.\nrule: { pattern: { context: len($A), strictness: relaxed } }\n",
    );
    write(
        root,
        "job.py",
        "print(one)\nlen(two)\nwith ctx:\n    print(three)\nprint(len(four))  # ast-grep-ignore: local/no-print, local/no-length\nx = 1  # ast-grep-ignore: local/no-print\n",
    );
    write(root, "broken.py", "print(five)\nlen(six)\ndef (\n");
    let found = report(
        xpd(root)
            .args(["check", "job.py", "broken.py"])
            .env("XPD_NO_CACHE", "1"),
    );
    let mut lines: Vec<String> = found["issues"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|issue| ["local", "xpd"].contains(&issue["package"].as_str().unwrap()))
        .map(|issue| {
            let text = |key: &str| issue[key].as_str().unwrap().to_owned();
            format!("{}:{} {}", text("file"), issue["line"], text("rule"))
        })
        .collect();
    lines.sort();
    assert_eq!(
        lines,
        [
            "broken.py:1 no-print",
            "broken.py:2 no-length",
            "job.py:1 no-print",
            "job.py:2 no-length",
            "job.py:6 unused-suppression",
        ]
    );
    let catalog = checked(xpd(root).args(["catalog", "--format", "json"]));
    let catalog: Vec<Value> = serde_json::from_str(&catalog).unwrap();
    let engine = |rule: &str| {
        let mut entries = catalog.iter();
        let entry = entries.find(|entry| entry["rule"] == rule).unwrap();
        entry["engine"].as_str().unwrap()
    };
    assert_eq!(engine("no-print"), "compiled");
    assert_eq!(engine("no-length"), "ast-grep");
}
