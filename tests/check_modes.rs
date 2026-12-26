use serde_json::{Value, json};
use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use tempfile::TempDir;

#[path = "check_modes/duplicates.rs"]
mod duplicates;
#[path = "check_modes/hardening.rs"]
mod hardening;
#[path = "check_modes/namedtuple.rs"]
mod namedtuple;
#[path = "check_modes/numpy_rules.rs"]
mod numpy_rules;
#[path = "check_modes/pandas_rules.rs"]
mod pandas_rules;
#[path = "check_modes/python_rules.rs"]
mod python_rules;
#[path = "check_modes/reference_surnames.rs"]
mod reference_surnames;
#[path = "check_modes/shallow_forwarders.rs"]
mod shallow_forwarders;
#[path = "check_modes/sklearn_rules.rs"]
mod sklearn_rules;
#[path = "check_modes/specialist_packs.rs"]
mod specialist_packs;
#[path = "check_modes/wayfinder.rs"]
mod wayfinder;
#[path = "check_modes/workspace.rs"]
mod workspace;

const XPD: &str = env!("CARGO_BIN_EXE_xpd");
const ROOT: &str = env!("CARGO_MANIFEST_DIR");
const WRAPPER: &str = "untangle/single-use-wrapper";
const RENAME: &str = "python/generic-verb-name";
const REEXPORT: &str = "untangle/private-import-reexport";
const MOCK: &str = "python/mock-return-echo";
const DUPLICATE: &str = "untangle/duplicate-definition";

fn write(root: &Path, name: &str, body: &str) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

fn read(root: &Path, name: &str) -> String {
    fs::read_to_string(root.join(name)).unwrap()
}

fn project(config: &str, files: &[(&str, &str)]) -> TempDir {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "pyproject.toml", config);
    for (name, body) in files {
        write(dir.path(), name, body);
    }
    dir
}

fn xpd(root: &Path) -> Command {
    let mut cmd = Command::new(XPD);
    cmd.current_dir(root).env("XPD_NO_CACHE", "1");
    cmd
}

fn report(cmd: &mut Command, codes: &[i32]) -> Value {
    let out = cmd.args(["--format", "json"]).output().unwrap();
    assert!(
        codes.contains(&out.status.code().unwrap()),
        "{cmd:?}: {out:?}"
    );
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {out:?}"))
}

fn check(root: &Path, args: &[&str]) -> Value {
    report(xpd(root).arg("check").args(args), &[0, 1])
}

fn plans(root: &Path, target: &str, rule: &str) -> Value {
    report(
        xpd(root).args(["check", target, "--plan", "--rule", rule]),
        &[0],
    )
}

fn answer(plan: &Value, params: &Value) -> Value {
    json!({"plan_id": plan["plan_id"], "file_sha256": plan["file_sha256"], "params": params})
}

fn apply(root: &Path, target: &str, rules: &[&str], answers: &[Value]) -> Output {
    let mut child = xpd(root)
        .args(["check", target, "--apply-plan", "-"])
        .args(rules)
        .args(["--format", "json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(json!({"answers": answers}).to_string().as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn apply_one(root: &Path, target: &str, rule: &str, plan: &Value, params: &Value) -> bool {
    let out = apply(root, target, &["--rule", rule], &[answer(plan, params)]);
    assert!(out.status.code().is_some(), "{out:?}");
    out.status.success()
}

fn rows<'a>(data: &'a Value, key: &str) -> &'a [Value] {
    data.get(key)
        .map_or(&[], |v| v.as_array().unwrap().as_slice())
}

fn only<'a>(data: &'a Value, key: &str) -> &'a Value {
    let [one] = rows(data, key) else {
        panic!("expected one {key}: {data}")
    };
    one
}

fn file(item: &Value) -> &str {
    let path = item["file"].as_str().unwrap();
    path.strip_prefix("./").unwrap_or(path)
}

fn python(root: &Path, expr: &str) -> Output {
    Command::new("python3")
        .current_dir(root)
        .env("PYTHONPATH", root)
        .args(["-B", "-c", expr])
        .output()
        .unwrap()
}

fn behavior(root: &Path, expr: &str) {
    let out = python(root, expr);
    assert!(out.status.success(), "{expr}: {out:?}");
}

fn advisory(item: &Value, kind: &str) {
    assert!(item["fix"].is_null(), "{item}");
    assert_eq!(item["fix_plan"], kind, "{item}");
}

#[test]
fn a_class_of_the_project_gets_no_library_findings() {
    let methods = "    def groupby(self, key):\n        return self\n\n    def apply(self, function):\n        return self\n\n    def drop(self, columns=None, inplace=False):\n        return self\n\n    def merge(self, other, on=None):\n        return self\n\n    def append(self, other):\n        return self\n\n    def sort_values(self, key):\n        return self\n\n    def reset_index(self, drop=False):\n        return self\n\n    def unique(self):\n        return [1]\n\n    @property\n    def loc(self):\n        return {}\n";
    let uses = "    r.drop(columns=['a'], inplace=True)\n    r.groupby('a').apply(lambda g: g)\n    r.merge(other, on='k')\n    r.loc[0]['a'] = 1\n    r.loc[0, 'a'] = 1\n    x = r.append(other)\n    y = r.sort_values('a').reset_index(drop=True)\n    return x, y, len(r.unique())\n";
    let header = "import numpy as np\nimport pandas as pd\n";
    let local = format!(
        "{header}\n\nclass Registry:\n{methods}\n\ndef use(other):\n    r = Registry()\n{uses}"
    );
    let imported =
        format!("{header}from reg import Registry\n\n\ndef use(r: Registry, other):\n{uses}");
    let frame = format!("{header}\n\ndef use(r: pd.DataFrame, other):\n{uses}");
    let dir = project(
        "[project]\nname = \"app\"\n",
        &[
            ("reg.py", &format!("class Registry:\n{methods}")),
            ("local.py", &local),
            ("imported.py", &imported),
            ("frame.py", &frame),
        ],
    );
    let pandas = |file: &str| {
        let report = check(dir.path(), &[file]);
        (rows(&report, "issues").iter())
            .filter(|issue| issue["package"] == "pandas")
            .map(|issue| format!("{}:{}", issue["line"], issue["rule"]))
            .collect::<Vec<_>>()
    };
    assert_eq!(pandas("local.py"), Vec::<String>::new());
    assert_eq!(pandas("imported.py"), Vec::<String>::new());
    assert!(pandas("frame.py").len() >= 6, "{:?}", pandas("frame.py"));
}

#[test]
fn cli_modes() {
    let out = xpd(Path::new(ROOT))
        .args(["check", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8(out.stdout).unwrap();
    for flag in [
        "--fix",
        "--unsafe-fixes",
        "--plan",
        "--apply-plan",
        "--strict-clean",
        "--audit",
    ] {
        assert!(help.contains(flag), "{flag}");
    }
}

#[test]
fn ansi_reset() {
    let out = xpd(Path::new(ROOT))
        .args([
            "check",
            "samples/good.py",
            "--format",
            "text",
            "--color",
            "always",
        ])
        .output()
        .unwrap();
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(
        err.contains("\x1b[") && err.contains("xpd:\x1b[0m "),
        "{err}"
    );
}

#[test]
fn launch_guidance() {
    for old in [
        "present",
        "charts",
        "tables",
        "views",
        "data-prep",
        "time-series",
        "feature-engineering",
        "modeling",
        "math-opt",
        "dspy",
        "quest",
    ] {
        let launch = match old {
            "present" | "charts" | "tables" | "views" => "uvx xpv@latest look".to_owned(),
            "quest" => "uvx xpo@latest quest".to_owned(),
            _ => format!("uvx xpo@latest workflow start {old}"),
        };
        let out = xpd(Path::new(ROOT)).arg(old).output().unwrap();
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(
            !out.status.success() && err.contains(&launch) && !err.contains("uv tool install"),
            "{old}: {err}"
        );
    }
    for cmd in ["find", "check", "equiv"] {
        let out = xpd(Path::new(ROOT)).args([cmd, "--help"]).output().unwrap();
        let help = String::from_utf8(out.stdout).unwrap();
        let examples = help.split_once("Examples:").unwrap().1.trim();
        assert!(
            !examples.is_empty()
                && examples
                    .lines()
                    .all(|l| l.trim().starts_with(&format!("uvx xpd@latest {cmd} "))),
            "{examples}"
        );
    }
}

#[test]
fn audit_next_launches() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    write(
        root,
        "bad.py",
        r"import numpy as np

def f(x, y):
    return np.alltrue(x) and bool(y)
",
    );
    let bare = regex::Regex::new(r"`xpd (check|fix|plan|apply-plan|audit|find|catalog)\b").unwrap();
    let audit = check(root, &[".", "--strict-clean"]);
    let step = &audit["next"];
    assert!(
        step["command"]
            .as_str()
            .unwrap()
            .starts_with("uvx xpd@latest check ")
    );
    let then = step["then"].as_str().unwrap();
    assert!(
        then.contains("`uvx xpd@latest audit ") && !bare.is_match(then),
        "{then}"
    );
    let hint = xpd(root)
        .args(["check", "bad.py", "--rule", "no-such/rule"])
        .output()
        .unwrap();
    let err = String::from_utf8(hint.stderr).unwrap();
    assert!(
        err.contains("`uvx xpd@latest find ") && !bare.is_match(&err),
        "{err}"
    );
}

#[test]
fn convergence() {
    let dir = project(
        r#"[project]
name = "sample"
version = "0.1.0"
"#,
        &[(
            "bad.py",
            r"import numpy as np

def f(x, y):
    return np.alltrue(x) and bool(y)
",
        )],
    );
    let root = dir.path();
    let target = root.join("bad.py");
    let data = report(xpd(root).arg("check").arg(&target).arg("--fix"), &[0]);
    assert!(
        data["fixed"].as_u64().unwrap() >= 1 && rows(&data, "issues").is_empty(),
        "{data}"
    );
    report(
        xpd(root).arg("check").arg(target).arg("--strict-clean"),
        &[0],
    );
}

#[test]
fn plan_mode() {
    let dir = project(
        r#"[project]
name = "plandemo"
version = "0.1.0"
"#,
        &[(
            "merge.py",
            r"import pandas as pd

def join_frames(a: pd.DataFrame, b: pd.DataFrame) -> pd.DataFrame:
    return pd.merge(a, b, on='k')
",
        )],
    );
    let root = dir.path();
    let path = root.join("merge.py");
    let target = path.to_str().unwrap();
    let data = report(xpd(root).args(["check", target, "--plan"]), &[0]);
    let first = &rows(&data, "plans")[0];
    let out = apply(root, target, &[], &[answer(first, &first["candidates"][0])]);
    assert!(out.status.success(), "{out:?}");
    let applied: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(applied["applied"].as_u64().unwrap() >= 1 && read(root, target).contains("validate="));
}

#[test]
fn zero_dead_zone() {
    let root = Path::new(ROOT);
    let data = check(root, &["samples", "--unsafe-fixes"]);
    let mut count = 0;
    for item in rows(&data, "issues") {
        assert!(
            !item["fix"].is_null() || !item["fix_plan"].is_null(),
            "{item}"
        );
        if item["package"] == "optimize"
            && item["fix"].is_null()
            && item["fix_plan"].as_str().is_some_and(|s| !s.is_empty())
        {
            count += 1;
        }
    }
    assert!(count > 0, "expected plan-only optimize issues in samples");
    assert!(
        plans(root, "samples", "optimize")["total_plans"]
            .as_u64()
            .unwrap()
            >= count
    );
}

#[test]
fn audit_since_package_check_clean_tree() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    write(root, ".gitignore", ".venv/\n");
    write(
        root,
        "pyproject.toml",
        "[project]\nname = \"demo\"\nversion = \"0.1.0\"\ndependencies = [\"pandas\"]\n",
    );
    write(
        root,
        "tests/metrics.py",
        "import pandas as pd\n\n\ndef spread(frame: pd.DataFrame) -> float:\n    return float(frame[\"x\"].std())\n",
    );
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    };
    git(&["init", "--quiet"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "user.name", "Test"]);
    git(&["add", "."]);
    git(&["commit", "--quiet", "-m", "init"]);

    let venv = root.join(".venv");
    write(
        root,
        ".venv/lib/python3.13/site-packages/pandas-2.2.0.dist-info/METADATA",
        "Metadata-Version: 2.1\nName: pandas\nVersion: 2.2.0\n",
    );
    let other_venv = TempDir::new().unwrap();
    for dist in ["pandas-2.2.0", "bottleneck-1.4.2"] {
        write(
            other_venv.path(),
            &format!("lib/python3.13/site-packages/{dist}.dist-info/METADATA"),
            "Metadata-Version: 2.1\n",
        );
    }

    let direct = report(
        xpd(root).env_remove("VIRTUAL_ENV").args([
            "check",
            "tests",
            "--rule",
            "pandas/missing-bottleneck",
        ]),
        &[0],
    );
    let issue = only(&direct, "issues");
    let message = issue["message"].as_str().unwrap();
    assert!(
        message.contains("first at tests/metrics.py:5"),
        "expected relative {{first}} path, got: {message}"
    );
    assert!(
        !message.contains(&root.display().to_string()),
        "leaked absolute path in message: {message}"
    );

    let cache_dir = TempDir::new().unwrap();
    for (target, virtual_env, no_cache) in [
        ("tests", None, true),
        ("tests", Some(venv.as_os_str()), true),
        ("tests", Some(other_venv.path().as_os_str()), true),
        (".", None, true),
        (".", Some(venv.as_os_str()), false),
        (".", Some(venv.as_os_str()), false),
    ] {
        let mut cmd = Command::new(XPD);
        cmd.current_dir(root)
            .env("XDG_CACHE_HOME", cache_dir.path())
            .args(["check", target, "--since", "HEAD", "--fail-on-regression"]);
        if no_cache {
            cmd.env("XPD_NO_CACHE", "1");
        } else {
            cmd.env_remove("XPD_NO_CACHE");
        }
        match virtual_env {
            Some(env_path) => {
                cmd.env("VIRTUAL_ENV", env_path);
            }
            None => {
                cmd.env_remove("VIRTUAL_ENV");
            }
        }
        let audit = report(&mut cmd, &[0]);
        assert_eq!(
            audit["regression"], false,
            "{target} {virtual_env:?}: {audit}"
        );
        assert_eq!(
            audit["check"]["new"], 0,
            "{target} {virtual_env:?}: {audit}"
        );
        assert_eq!(
            audit["check"]["resolved"], 0,
            "{target} {virtual_env:?}: {audit}"
        );
        assert!(
            audit["check"]["total"].as_u64().unwrap() >= 1
                && audit["check"]["total"] == audit["check"]["was"],
            "expected package check in both trees: {audit}"
        );
    }

    fs::remove_file(root.join("pyproject.toml")).unwrap();
    git(&["add", "-A"]);
    git(&["commit", "--quiet", "-m", "drop pyproject"]);
    let no_pyproject = report(
        xpd(root).env_remove("VIRTUAL_ENV").args([
            "check",
            "tests",
            "--since",
            "HEAD",
            "--fail-on-regression",
        ]),
        &[0],
    );
    assert_eq!(no_pyproject["regression"], false, "{no_pyproject}");
    assert_eq!(no_pyproject["check"]["new"], 0, "{no_pyproject}");
    assert_eq!(no_pyproject["check"]["resolved"], 0, "{no_pyproject}");
    assert!(
        no_pyproject["check"]["total"].as_u64().unwrap() >= 1
            && no_pyproject["check"]["total"] == no_pyproject["check"]["was"],
        "{no_pyproject}"
    );
}
