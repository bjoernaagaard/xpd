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
