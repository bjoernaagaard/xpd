//! Pytest hardening, structural `conftest.py`, multi-testpaths, and child `ruff.toml` oracles (U16-U25).

use std::env;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use anyhow::{Context, Result, ensure};
use serde_json::Value;

use crate::{
    COOLDOWN_TY_FIXTURE, Harness, SuiteEntry, has_blocking_change, has_change_id, xpd_json,
};

/// Public guard function name shared by scikit-power and the managed `conftest.py`.
const GUARD_NAME: &str = "forbid_monkeypatch";

/// Scikit-power style `tests/conftest.py` with the public guard and both hooks.
const PUBLIC_GUARD: &str = "\
from typing import NoReturn

import pytest


def forbid_monkeypatch(target: str) -> NoReturn:
    message = f\"{target}: test policy forbids the monkeypatch fixture\"
    raise pytest.UsageError(message)


def pytest_collection_modifyitems(items: list[pytest.Item]) -> None:
    for item in items:
        if isinstance(item, pytest.Function) and \"monkeypatch\" in item.fixturenames:
            forbid_monkeypatch(item.nodeid)


def pytest_fixture_setup(fixturedef: pytest.FixtureDef[object]) -> None:
    if fixturedef.argname == \"monkeypatch\":
        forbid_monkeypatch(fixturedef.argname)
";

const GUARD_CHANGE_ID: &str = "pytest:conftest-monkeypatch-guard";

pub(crate) fn suites() -> Vec<SuiteEntry> {
    vec![
        ("pytest_u16_public_guard", case_u16_public_guard),
        (
            "pytest_u17_hook_collision_blocks",
            case_u17_hook_collision_blocks,
        ),
        ("pytest_u18_structural_merge", case_u18_structural_merge),
        (
            "pytest_u19_runtime_monkeypatch",
            case_u19_runtime_monkeypatch,
        ),
        (
            "pytest_u20_filterwarnings_prepend",
            case_u20_filterwarnings_prepend,
        ),
        (
            "pytest_u21_compact_warning_flags",
            case_u21_compact_warning_flags,
        ),
        (
            "pytest_u22_paired_value_tokens",
            case_u22_paired_value_tokens,
        ),
        (
            "pytest_u23_forbidden_empty_param_marks",
            case_u23_forbidden_empty_param_marks,
        ),
        (
            "pytest_u24_testpaths_canonical",
            case_u24_testpaths_canonical,
        ),
        ("pytest_u25_child_ruff_toml", case_u25_child_ruff_toml),
    ]
}

/// Legacy underscore guard text built without spelling the excised identifier in source.
fn legacy_guard() -> String {
    PUBLIC_GUARD.replace(GUARD_NAME, &format!("_{GUARD_NAME}"))
}

/// Writes a minimal pytest project with `src/demo`, `tests/test_demo.py`, and an optional conftest.
fn write_pytest_project(dir: &Path, pyproject_extra: &str, conftest: Option<&str>) -> Result<()> {
    fs::create_dir_all(dir.join("src/demo"))?;
    fs::create_dir_all(dir.join("tests"))?;
    fs::write(
        dir.join("src/demo/__init__.py"),
        "def add(a: int, b: int) -> int:\n    return a + b\n",
    )?;
    fs::write(
        dir.join("tests/test_demo.py"),
        "from demo import add\n\n\ndef test_add() -> None:\n    assert add(2, 3) == 5\n",
    )?;
    fs::write(
        dir.join("pyproject.toml"),
        format!(
            "[project]\nname = \"demo\"\nversion = \"0.1.0\"\nrequires-python = \">=3.14\"\n{pyproject_extra}"
        ),
    )?;
    fs::write(dir.join(".python-version"), "3.14\n")?;
    if let Some(text) = conftest {
        fs::write(dir.join("tests/conftest.py"), text)?;
    }
    Ok(())
}

fn plan_json(h: &Harness, dir: &Path) -> Result<Value> {
    xpd_json(h, dir, &["doctor", "--format", "json"], 0)
}

/// The planned `after` text of managed file `rel`, if the plan writes it.
fn managed_after(plan: &Value, rel: &str) -> Option<String> {
    plan["managed_files"].as_array().and_then(|files| {
        files
            .iter()
            .find(|f| f["path"].as_str() == Some(rel))
            .and_then(|f| f["after"].as_str())
            .map(str::to_owned)
    })
}

/// Whether any blocking conflict names `file`.
fn has_blocking_conflict_on(plan: &Value, file: &str) -> bool {
    plan["conflicts"].as_array().is_some_and(|items| {
        items
            .iter()
            .any(|c| c["severity"].as_str() == Some("blocking") && c["file"].as_str() == Some(file))
    })
}

/// Runs an external tool with stripped `GIT_*`, isolated XDG config, and the harness uv cache.
fn tool(h: &Harness, program: &str, args: &[&str], dir: &Path) -> Result<Output> {
    let mut cmd = Command::new(program);
    cmd.args(args).current_dir(dir);
    for (key, _) in env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(&key);
        }
    }
    cmd.env("XDG_CONFIG_HOME", &h.xdg);
    cmd.env("UV_CACHE_DIR", &h.uv_cache);
    cmd.output()
        .with_context(|| format!("cannot execute `{program}` in {}", dir.display()))
}

fn out_text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn case_u16_public_guard(h: &Harness) -> Result<()> {
    let fresh = h.repo("u16-fresh")?;
    write_pytest_project(&fresh, "", None)?;
    let plan = plan_json(h, &fresh)?;
    let after = managed_after(&plan, "tests/conftest.py")
        .context("fresh repo plan must create tests/conftest.py")?;
    ensure!(
        after.contains(&format!("def {GUARD_NAME}(")) && !after.contains(&format!("_{GUARD_NAME}")),
        "fresh tests/conftest.py must define public `def {GUARD_NAME}`: {after}"
    );

    let legacy = h.repo("u16-legacy")?;
    write_pytest_project(&legacy, "", Some(&legacy_guard()))?;
    let plan = plan_json(h, &legacy)?;
    ensure!(
        has_blocking_change(&plan, GUARD_CHANGE_ID)
            || has_blocking_conflict_on(&plan, "tests/conftest.py"),
        "legacy underscore guard must be blocking drift on tests/conftest.py: {plan}"
    );

    let public = h.repo("u16-public")?;
    write_pytest_project(&public, "", Some(PUBLIC_GUARD))?;
    let plan = plan_json(h, &public)?;
    ensure!(
        !has_change_id(&plan, GUARD_CHANGE_ID)
            && !has_blocking_conflict_on(&plan, "tests/conftest.py")
            && managed_after(&plan, "tests/conftest.py").is_none(),
        "scikit-power public guard must report zero conftest drift: {plan}"
    );
    Ok(())
}

/// Whether a blocking conflict on `file` mentions every needle.
fn conflict_on_mentions(plan: &Value, file: &str, needles: &[&str]) -> bool {
    plan["conflicts"].as_array().is_some_and(|items| {
        items.iter().any(|c| {
            c["severity"].as_str() == Some("blocking")
                && c["file"].as_str() == Some(file)
                && c["message"]
                    .as_str()
                    .is_some_and(|m| needles.iter().all(|n| m.contains(n)))
        })
    })
}

/// Asserts `--check` and refused `--apply` both exit 1 and leave `tests/conftest.py` byte-identical.
fn verify_conftest_refused(h: &Harness, dir: &Path, label: &str) -> Result<()> {
    let before = fs::read(dir.join("tests/conftest.py"))?;
    let check = h.xpd(&["doctor", "--check", "--format", "json"], dir)?;
    ensure!(
        check.status.code() == Some(1),
        "{label}: `xpd doctor --check` must exit 1, got {:?}",
        check.status.code()
    );
    let apply = h.xpd(&["doctor", "--apply", "--format", "json"], dir)?;
    ensure!(
        apply.status.code() == Some(1),
        "{label}: refused `xpd doctor --apply` must exit 1, got {:?}: {}",
        apply.status.code(),
        out_text(&apply)
    );
    ensure!(
        fs::read(dir.join("tests/conftest.py"))? == before,
        "{label}: refused --apply rewrote tests/conftest.py"
    );
    Ok(())
}

fn case_u17_hook_collision_blocks(h: &Harness) -> Result<()> {
    let legacy = legacy_guard();
    let fixtures: [(&str, &str, &[&str]); 3] = [
        (
            "u17-undecorated",
            "import pytest\n\n\ndef pytest_collection_modifyitems(items: list[pytest.Item]) -> None:\n    items.reverse()\n",
            &["pytest_collection_modifyitems"],
        ),
        (
            "u17-hookimpl",
            "import pytest\n\n\n@pytest.hookimpl(tryfirst=True)\ndef pytest_fixture_setup(fixturedef: pytest.FixtureDef[object]) -> None:\n    del fixturedef\n",
            &["pytest_fixture_setup"],
        ),
        (
            "u17-legacy",
            &legacy,
            &["pytest_collection_modifyitems", "pytest_fixture_setup"],
        ),
    ];
    for (name, conftest, hooks) in fixtures {
        let dir = h.repo(name)?;
        write_pytest_project(&dir, COOLDOWN_TY_FIXTURE, Some(conftest))?;
        let plan = plan_json(h, &dir)?;
        let mut needles = vec!["tests/conftest.py"];
        needles.extend_from_slice(hooks);
        ensure!(
            conflict_on_mentions(&plan, "tests/conftest.py", &needles),
            "{name}: plan must emit a blocking conflict naming tests/conftest.py and {hooks:?}: {plan}"
        );
        ensure!(
            managed_after(&plan, "tests/conftest.py").is_none(),
            "{name}: plan must not write tests/conftest.py on a hook collision"
        );
        verify_conftest_refused(h, &dir, name)?;
    }
    Ok(())
}

/// Runs `xpd doctor --apply` and requires success.
fn apply_ok(h: &Harness, dir: &Path, label: &str) -> Result<()> {
    let apply = h.xpd(&["doctor", "--apply", "--format", "json"], dir)?;
    ensure!(
        apply.status.success(),
        "{label}: `xpd doctor --apply` failed: {}",
        out_text(&apply)
    );
    Ok(())
}

/// Runs the real locked `pytest` from the project environment and returns its exit code and output.
fn locked_pytest(h: &Harness, dir: &Path, args: &[&str]) -> Result<(Option<i32>, String)> {
    let mut full = vec!["run", "--locked", "pytest", "-p", "no:cacheprovider"];
    full.extend_from_slice(args);
    let out = tool(h, "uv", &full, dir)?;
    Ok((out.status.code(), out_text(&out)))
}

/// Reads `[tool.pytest].<key>` as a string list from `pyproject.toml`.
fn pytest_string_array(dir: &Path, key: &str) -> Result<Vec<String>> {
    let doc: toml_edit::DocumentMut = fs::read_to_string(dir.join("pyproject.toml"))?.parse()?;
    Ok(doc["tool"]["pytest"][key]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default())
}

const PYTEST_VERSION_LINE: &str = "pytest 9.2.0";

fn case_u20_filterwarnings_prepend(h: &Harness) -> Result<()> {
    let ignore = "ignore:legacy third party:DeprecationWarning";
    let dir = h.repo("u20-prepend")?;
    write_pytest_project(
        &dir,
        &format!("{COOLDOWN_TY_FIXTURE}\n[tool.pytest]\nfilterwarnings = [\"{ignore}\"]\n"),
        None,
    )?;
    fs::write(
        dir.join("tests/test_warnings.py"),
        "import warnings\n\n\ndef test_ignored_deprecation() -> None:\n    warnings.warn(\"legacy third party api\", DeprecationWarning, stacklevel=1)\n\n\ndef test_unexpected_user_warning() -> None:\n    warnings.warn(\"surprise\", UserWarning, stacklevel=1)\n",
    )?;
    apply_ok(h, &dir, "u20-prepend")?;
    let (code, text) = locked_pytest(h, &dir, &["--version"])?;
    ensure!(
        code == Some(0) && text.contains(PYTEST_VERSION_LINE),
        "locked environment must run {PYTEST_VERSION_LINE}: {text}"
    );
    let (code, text) = locked_pytest(
        h,
        &dir,
        &["tests/test_warnings.py::test_ignored_deprecation"],
    )?;
    ensure!(
        code == Some(0),
        "ignored DeprecationWarning must pass under prepended error (exit 0), got {code:?}: {text}"
    );
    let (code, text) = locked_pytest(
        h,
        &dir,
        &["tests/test_warnings.py::test_unexpected_user_warning"],
    )?;
    ensure!(
        code == Some(1) && text.contains("UserWarning"),
        "unexpected UserWarning must fail under prepended error (exit 1), got {code:?}: {text}"
    );

    let filters = pytest_string_array(&dir, "filterwarnings")?;
    ensure!(
        filters == ["error", ignore],
        "filterwarnings must be [\"error\", \"{ignore}\"], got {filters:?}"
    );

    let kept = h.repo("u20-kept")?;
    write_pytest_project(
        &kept,
        "\n[tool.pytest]\nfilterwarnings = [\"default::PendingDeprecationWarning\", \"error\"]\n",
        None,
    )?;
    let plan = plan_json(h, &kept)?;
    ensure!(
        !has_change_id(&plan, "pytest:filterwarnings"),
        "existing error filter must keep user order with zero filterwarnings drift: {plan}"
    );
    Ok(())
}

/// Required addopts appended after forbidden flags are stripped from `["-ra"]`.
const CONVERGED_ADDOPTS: [&str; 4] = ["-ra", "--import-mode=importlib", "-p", "no:doctest"];

/// TOML array literal for `tokens`.
fn toml_str_array(tokens: &[&str]) -> String {
    let quoted: Vec<String> = tokens.iter().map(|t| format!("\"{t}\"")).collect();
    format!("[{}]", quoted.join(", "))
}

fn case_u21_compact_warning_flags(h: &Harness) -> Result<()> {
    let dump = h.xpd(&["doctor", "--dump-spec"], &h.scratch)?;
    ensure!(
        dump.status.success(),
        "dump-spec failed: {}",
        out_text(&dump)
    );
    let spec: Value = serde_json::from_slice(&dump.stdout)?;
    let forbidden: Vec<&str> = spec["pytest"]["forbidden_addopts"]
        .as_array()
        .context("dump-spec missing pytest.forbidden_addopts")?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for flag in ["--numprocesses", "-W", "--pythonwarnings"] {
        ensure!(
            forbidden.contains(&flag),
            "dump-spec forbidden_addopts must list `{flag}`: {forbidden:?}"
        );
    }

    let dir = h.repo("u21-compact")?;
    let addopts = toml_str_array(&[
        "-pno:warnings",
        "-Wignore",
        "--pythonwarnings=ignore",
        "--numprocesses=auto",
        "-ra",
    ]);
    write_pytest_project(
        &dir,
        &format!("{COOLDOWN_TY_FIXTURE}\n[tool.pytest]\naddopts = {addopts}\n"),
        None,
    )?;
    apply_ok(h, &dir, "u21-compact")?;
    let opts = pytest_string_array(&dir, "addopts")?;
    ensure!(
        opts == CONVERGED_ADDOPTS,
        "compact and long warning/worker flags must be stripped, keeping -ra: {opts:?}"
    );
    Ok(())
}

fn case_u22_paired_value_tokens(h: &Harness) -> Result<()> {
    let pairs: [(&str, &str); 13] = [
        ("--reruns", "3"),
        ("--reruns-delay", "2"),
        ("--count", "5"),
        ("--repeat-scope", "session"),
        ("--allow-hosts", "127.0.0.1"),
        ("--cov", "demo"),
        ("--cov-fail-under", "90"),
        ("-n", "auto"),
        ("--numprocesses", "4"),
        ("--dist", "loadfile"),
        ("--doctest-glob", "*.rst"),
        ("-W", "ignore::DeprecationWarning"),
        ("--pythonwarnings", "ignore::UserWarning"),
    ];
    let mut tokens: Vec<&str> = pairs
        .iter()
        .flat_map(|(flag, value)| [*flag, *value])
        .collect();
    tokens.extend(["--reruns", "-ra"]);
    let dir = h.repo("u22-paired")?;
    write_pytest_project(
        &dir,
        &format!(
            "{COOLDOWN_TY_FIXTURE}\n[tool.pytest]\naddopts = {}\n",
            toml_str_array(&tokens)
        ),
        None,
    )?;
    apply_ok(h, &dir, "u22-paired")?;
    let (code, text) = locked_pytest(h, &dir, &["--collect-only", "-q"])?;
    ensure!(
        matches!(code, Some(0 | 5)),
        "pytest --collect-only must exit 0 or 5 with zero orphaned value tokens, got {code:?}: {text}"
    );
    let opts = pytest_string_array(&dir, "addopts")?;
    ensure!(
        opts == CONVERGED_ADDOPTS,
        "all 13 flags and their values must be removed while -ra survives: {opts:?}"
    );
    Ok(())
}

/// TOML `[[tool.xpd.doctor.waivers]]` entry appended to a converged `pyproject.toml`.
fn waiver_block(id: &str) -> String {
    format!("\n[[tool.xpd.doctor.waivers]]\nid = \"{id}\"\nreason = \"oracle fixture waiver\"\n")
}

/// Copies the converged base into a fresh repo and rewrites its `pyproject.toml`.
fn converged_variant(
    h: &Harness,
    base: &Path,
    name: &str,
    pyproject: &str,
) -> Result<std::path::PathBuf> {
    let dir = h.repo(name)?;
    for rel in [
        "src/demo/__init__.py",
        "tests/test_demo.py",
        "tests/conftest.py",
        "tests/ruff.toml",
        "uv.lock",
        ".python-version",
    ] {
        let to = dir.join(rel);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(base.join(rel), &to)?;
    }
    fs::write(dir.join("pyproject.toml"), pyproject)?;
    Ok(dir)
}

fn case_u23_forbidden_empty_param_marks(h: &Harness) -> Result<()> {
    let base = h.repo("u23-base")?;
    write_pytest_project(&base, COOLDOWN_TY_FIXTURE, None)?;
    apply_ok(h, &base, "u23-base")?;
    xpd_json(h, &base, &["doctor", "--check", "--format", "json"], 0)?;
    let clean = fs::read_to_string(base.join("pyproject.toml"))?;
    let default_mark = "empty_parameter_set_mark = \"fail_at_collect\"";
    ensure!(
        clean.contains(default_mark),
        "converged base must hold `{default_mark}`"
    );
    for mark in ["skip", "xfail"] {
        let weakened = format!(
            "{}{}",
            clean.replace(
                default_mark,
                &format!("empty_parameter_set_mark = \"{mark}\"")
            ),
            waiver_block("pytest:empty_parameter_set_mark")
        );
        let dir = converged_variant(h, &base, &format!("u23-{mark}"), &weakened)?;
        let plan = xpd_json(h, &dir, &["doctor", "--check", "--format", "json"], 1)?;
        ensure!(
            conflict_on_mentions(&plan, "pyproject.toml", &["empty_parameter_set_mark", mark]),
            "`{mark}` must stay a blocking conflict when only the default-value waiver exists: {plan}"
        );
        let explicit = format!(
            "{weakened}{}",
            waiver_block("pytest:forbid:empty_parameter_set_mark")
        );
        let dir = converged_variant(h, &base, &format!("u23-{mark}-waived"), &explicit)?;
        let plan = xpd_json(h, &dir, &["doctor", "--check", "--format", "json"], 0)?;
        let waived = plan["conflicts"].as_array().is_some_and(|items| {
            items.iter().any(|c| {
                c["severity"].as_str() == Some("waived")
                    && c["message"]
                        .as_str()
                        .is_some_and(|m| m.contains("empty_parameter_set_mark"))
            })
        });
        ensure!(
            waived,
            "explicit pytest:forbid:empty_parameter_set_mark waiver must mark the `{mark}` conflict waived: {plan}"
        );
    }
    Ok(())
}

/// Sorted managed file paths in a plan.
fn managed_paths(plan: &Value) -> Vec<String> {
    let mut paths: Vec<String> = plan["managed_files"]
        .as_array()
        .map(|files| {
            files
                .iter()
                .filter_map(|f| f["path"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    paths.sort();
    paths
}

/// One U24 fixture: `testpaths`, the extra test directories created on disk, and the expected
/// managed child files.
struct TestpathsCase {
    name: &'static str,
    testpaths: &'static [&'static str],
    extra_dirs: &'static [&'static str],
    expected: &'static [&'static str],
}

const U24_CASES: [TestpathsCase; 4] = [
    TestpathsCase {
        name: "u24-a-multi",
        testpaths: &["tests", "e2e"],
        extra_dirs: &["tests", "e2e"],
        expected: &[
            "e2e/conftest.py",
            "e2e/ruff.toml",
            "tests/conftest.py",
            "tests/ruff.toml",
        ],
    },
    TestpathsCase {
        name: "u24-b-nested",
        testpaths: &["tests/e2e", "./tests/", "tests"],
        extra_dirs: &["tests/e2e"],
        expected: &["tests/conftest.py", "tests/ruff.toml"],
    },
    TestpathsCase {
        name: "u24-c-missing",
        testpaths: &["tests", "nonexistent"],
        extra_dirs: &[],
        expected: &["tests/conftest.py", "tests/ruff.toml"],
    },
    TestpathsCase {
        name: "u24-d-outside",
        testpaths: &["../outside"],
        extra_dirs: &[],
        expected: &[],
    },
];

fn case_u24_testpaths_canonical(h: &Harness) -> Result<()> {
    for TestpathsCase {
        name,
        testpaths,
        extra_dirs,
        expected,
    } in U24_CASES
    {
        let dir = h.repo(name)?;
        write_pytest_project(
            &dir,
            &format!(
                "\n[tool.pytest]\ntestpaths = {}\n",
                toml_str_array(testpaths)
            ),
            None,
        )?;
        for extra in extra_dirs {
            fs::create_dir_all(dir.join(extra))?;
            fs::write(
                dir.join(extra).join("test_extra.py"),
                "def test_extra() -> None:\n    assert 1 + 1 == 2\n",
            )?;
        }
        let plan = plan_json(h, &dir)?;
        let managed = managed_paths(&plan);
        ensure!(
            managed == expected,
            "{name}: managed child files must be {expected:?}, got {managed:?}"
        );
        let traversal = has_blocking_conflict_on(&plan, "pyproject.toml")
            && conflict_on_mentions(&plan, "pyproject.toml", &["testpaths", "../outside"]);
        ensure!(
            traversal == (name == "u24-d-outside"),
            "{name}: path-traversal conflict expected only for ../outside: {plan}"
        );
        let diff = plan["diff"].as_str().context("plan missing diff")?;
        ensure!(
            !diff.lines().any(|l| l.starts_with("-testpaths")),
            "{name}: plan must not rewrite user testpaths: {diff}"
        );
    }
    Ok(())
}

const RUFF_VERSION_LINE: &str = "ruff 0.17.6";

/// Runs real `ruff` and returns its exit code and combined output.
fn ruff(h: &Harness, dir: &Path, args: &[&str]) -> Result<(Option<i32>, String)> {
    let out = tool(h, "ruff", args, dir)?;
    Ok((out.status.code(), out_text(&out)))
}

/// Resolved `linter.src` roots that real Ruff reports for `file`.
fn ruff_src_roots(h: &Harness, dir: &Path, file: &str) -> Result<Vec<String>> {
    let (code, text) = ruff(h, dir, &["check", "--show-settings", "--no-cache", file])?;
    ensure!(
        code == Some(0),
        "ruff --show-settings {file} failed: {text}"
    );
    let mut roots = Vec::new();
    let mut inside = false;
    for line in text.lines() {
        if line.starts_with("linter.src = []") {
            return Ok(roots);
        }
        if line.starts_with("linter.src = [") {
            inside = true;
        } else if inside && line.trim() == "]" {
            return Ok(roots);
        } else if inside {
            roots.push(
                line.trim()
                    .trim_end_matches(',')
                    .trim_matches('"')
                    .to_owned(),
            );
        }
    }
    anyhow::bail!("ruff --show-settings {file} printed no linter.src block")
}

/// Exit code, diagnostic codes, and messages from `ruff check --select <rules>` on one file.
struct RuffFindings {
    code: Option<i32>,
    codes: Vec<String>,
    messages: String,
}

fn ruff_select(h: &Harness, dir: &Path, rules: &str, file: &str) -> Result<RuffFindings> {
    let out = tool(
        h,
        "ruff",
        &[
            "check",
            "--select",
            rules,
            "--no-fix",
            "--no-cache",
            "--output-format",
            "json",
            file,
        ],
        dir,
    )?;
    let items: Value = serde_json::from_slice(&out.stdout)
        .with_context(|| format!("ruff json output for {file}: {}", out_text(&out)))?;
    let list = items.as_array().context("ruff json is not an array")?;
    Ok(RuffFindings {
        code: out.status.code(),
        codes: list
            .iter()
            .filter_map(|d| d["code"].as_str().map(str::to_owned))
            .collect(),
        messages: list
            .iter()
            .filter_map(|d| d["message"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
    })
}

fn case_u25_child_ruff_toml(h: &Harness) -> Result<()> {
    let (code, text) = ruff(h, &h.scratch, &["--version"])?;
    ensure!(
        code == Some(0) && text.trim() == RUFF_VERSION_LINE,
        "oracle requires {RUFF_VERSION_LINE}, got {text}"
    );
    verify_default_src_and_inheritance(h)?;
    verify_nested_custom_src(h)
}

fn verify_default_src_and_inheritance(h: &Harness) -> Result<()> {
    let dir = h.repo("u25-default")?;
    write_pytest_project(
        &dir,
        &format!(
            "{COOLDOWN_TY_FIXTURE}\n[tool.ruff.lint.flake8-tidy-imports.banned-api]\n\"requests\".msg = \"Use httpx instead.\"\n"
        ),
        None,
    )?;
    fs::write(dir.join("tests/helpers.py"), "assert True\n")?;
    fs::create_dir_all(dir.join("tools"))?;
    fs::write(dir.join("tools/probe.py"), "assert True\n")?;
    let calls = "import asyncio\nimport time\n\nimport anyio\nimport requests\nimport trio\n\n\nasync def run() -> None:\n    time.sleep(1)\n    await asyncio.sleep(1)\n    await anyio.sleep(1)\n    await trio.sleep(1)\n    requests.get(\"https://example.com\", timeout=1)\n";
    fs::write(dir.join("tests/test_sleep.py"), calls)?;
    fs::write(dir.join("src/demo/sleepy.py"), calls)?;
    fs::write(
        dir.join("tests/test_grouped.py"),
        "import pytest\n\nimport demo\n",
    )?;
    fs::write(
        dir.join("tests/test_merged.py"),
        "import demo\nimport pytest\n",
    )?;
    apply_ok(h, &dir, "u25-default")?;

    let grouped = ruff_select(h, &dir, "I001", "tests/test_grouped.py")?;
    ensure!(
        grouped.code == Some(0) && grouped.codes.is_empty(),
        "default src must group demo as first-party (exit 0): {:?}",
        grouped.codes
    );
    let merged = ruff_select(h, &dir, "I001", "tests/test_merged.py")?;
    ensure!(
        merged.code == Some(1) && merged.codes == ["I001"],
        "merged third-party and first-party imports must fail I001 (exit 1): {:?}",
        merged.codes
    );
    let canonical = dir.canonicalize()?;
    let expected = vec![
        canonical.display().to_string(),
        canonical.join("src").display().to_string(),
    ];
    for file in [
        "tests/test_demo.py",
        "tests/helpers.py",
        "src/demo/__init__.py",
    ] {
        let roots = ruff_src_roots(h, &dir, file)?;
        ensure!(
            roots == expected,
            "{file}: resolved src {roots:?} != root {expected:?}"
        );
    }
    verify_inheritance(h, &dir)
}

fn verify_inheritance(h: &Harness, dir: &Path) -> Result<()> {
    let (code, text) = ruff(
        h,
        dir,
        &["check", "--show-settings", "--no-cache", "tests/helpers.py"],
    )?;
    ensure!(
        code == Some(0) && text.contains("linter.unresolved_target_version = 3.14"),
        "tests/helpers.py must resolve the 3.14 target: {text}"
    );
    let helpers = ruff_select(h, dir, "S101,INP001", "tests/helpers.py")?;
    ensure!(
        helpers.code == Some(0) && helpers.codes.is_empty(),
        "root test ignores must apply to tests/helpers.py: {:?}",
        helpers.codes
    );
    let probe = ruff_select(h, dir, "S101,INP001", "tools/probe.py")?;
    ensure!(
        probe.code == Some(1)
            && probe.codes.iter().any(|c| c == "S101")
            && probe.codes.iter().any(|c| c == "INP001"),
        "contrasting tools/probe.py must still raise S101 and INP001: {:?}",
        probe.codes
    );
    let child = ruff_select(h, dir, "TID251", "tests/test_sleep.py")?;
    ensure!(
        child.code == Some(1)
            && child.codes.len() == 5
            && child.messages.matches("Use httpx instead.").count() == 1
            && child.messages.matches("Test policy forbids sleep").count() == 4,
        "child must ban 4 sleeps plus root requests (5 TID251): {:?}\n{}",
        child.codes,
        child.messages
    );
    let root = ruff_select(h, dir, "TID251", "src/demo/sleepy.py")?;
    ensure!(
        root.code == Some(1)
            && root.codes == ["TID251"]
            && root.messages.contains("Use httpx instead."),
        "root must ban only requests (1 TID251): {:?}\n{}",
        root.codes,
        root.messages
    );
    Ok(())
}

fn verify_nested_custom_src(h: &Harness) -> Result<()> {
    let dir = h.repo("u25-nested")?;
    let abs_root = h.scratch.join("u25-absolute-src");
    fs::create_dir_all(abs_root.join("absmod"))?;
    fs::write(abs_root.join("absmod/__init__.py"), "")?;
    let abs_text = abs_root.canonicalize()?.display().to_string();
    let testpaths = ["qa/e2e", "tests/unit", "pkg/tests/e2e"];
    write_pytest_project(
        &dir,
        &format!(
            "{COOLDOWN_TY_FIXTURE}\n[tool.pytest]\ntestpaths = {}\n\n[tool.ruff]\nsrc = [\"first party\", \"{abs_text}\", \"pkgs/*\"]\n",
            toml_str_array(&testpaths)
        ),
        None,
    )?;
    for package in ["first party/libpkg", "pkgs/alpha/alphapkg"] {
        fs::create_dir_all(dir.join(package))?;
        fs::write(dir.join(package).join("__init__.py"), "")?;
    }
    for test_dir in testpaths {
        fs::create_dir_all(dir.join(test_dir))?;
        fs::write(
            dir.join(test_dir).join("test_order.py"),
            "import pytest\n\nimport absmod\nimport alphapkg\nimport libpkg\n",
        )?;
    }
    apply_ok(h, &dir, "u25-nested")?;
    let canonical = dir.canonicalize()?;
    let expected = vec![
        canonical.join("first party").display().to_string(),
        abs_text,
        canonical.join("pkgs/alpha").display().to_string(),
    ];
    let root_roots = ruff_src_roots(h, &dir, "first party/libpkg/__init__.py")?;
    ensure!(
        root_roots == expected,
        "root src {root_roots:?} != {expected:?}"
    );
    for test_dir in testpaths {
        let file = format!("{test_dir}/test_order.py");
        let roots = ruff_src_roots(h, &dir, &file)?;
        ensure!(
            roots == expected,
            "{file}: resolved src {roots:?} != root {expected:?}"
        );
        let order = ruff_select(h, &dir, "I001", &file)?;
        ensure!(
            order.code == Some(0) && order.codes.is_empty(),
            "{file}: custom packages must group as first-party: {:?}",
            order.codes
        );
    }
    Ok(())
}

/// Realistic existing `tests/conftest.py` layouts and the import block each must converge to.
const U18_LAYOUTS: [(&str, &str, &str); 4] = [
    (
        "u18-docstring-future",
        "\"\"\"Shared fixtures for the demo tests.\"\"\"\n\nfrom __future__ import annotations\n\nimport os\nfrom pathlib import Path\n\nimport pytest\n\n\n@pytest.fixture\ndef workdir() -> Path:\n    return Path(os.sep)\n",
        "\"\"\"Shared fixtures for the demo tests.\"\"\"\n\nfrom __future__ import annotations\n\nimport os\nfrom pathlib import Path\nfrom typing import NoReturn\n\nimport pytest\n\n\n@pytest.fixture\n",
    ),
    (
        "u18-typing-merge",
        "from typing import Iterator\n\nimport pytest\n\n\n@pytest.fixture\ndef numbers() -> Iterator[int]:\n    yield 1\n",
        "from typing import Iterator, NoReturn\n\nimport pytest\n\n\n@pytest.fixture\n",
    ),
    (
        "u18-bare-helper",
        "def helper() -> int:\n    return 1\n",
        "from typing import NoReturn\n\nimport pytest\n\n\ndef helper() -> int:\n",
    ),
    (
        "u18-first-party",
        "import os\n\nfrom demo import add\n\n\ndef total() -> int:\n    return add(len(os.sep), 1)\n",
        "import os\nfrom typing import NoReturn\n\nimport pytest\n\nfrom demo import add\n\n\ndef total() -> int:\n",
    ),
];

fn case_u18_structural_merge(h: &Harness) -> Result<()> {
    for (name, existing, head) in U18_LAYOUTS {
        let dir = h.repo(name)?;
        write_pytest_project(&dir, COOLDOWN_TY_FIXTURE, Some(existing))?;
        apply_ok(h, &dir, name)?;
        let merged = fs::read_to_string(dir.join("tests/conftest.py"))?;
        let lint = ruff_select(h, &dir, "E402,I001,F811,F401", "tests/conftest.py")?;
        ensure!(
            lint.code == Some(0) && lint.codes.is_empty(),
            "{name}: merged conftest.py must pass ruff E402/I001/F811/F401, got {:?}:\n{merged}",
            lint.codes
        );
        ensure!(
            merged.starts_with(head),
            "{name}: merged imports must start with\n{head}\ngot\n{merged}"
        );
        ensure!(
            merged.ends_with(&format!(
                "\n\n\n{}",
                &PUBLIC_GUARD[PUBLIC_GUARD.find("def ").unwrap_or(0)..]
            )),
            "{name}: guard body must follow two blank lines at the end:\n{merged}"
        );
        let plan = plan_json(h, &dir)?;
        ensure!(
            !has_change_id(&plan, GUARD_CHANGE_ID)
                && managed_after(&plan, "tests/conftest.py").is_none(),
            "{name}: merged conftest.py must converge with zero guard drift: {plan}"
        );
    }

    let broken = h.repo("u18-syntax-error")?;
    write_pytest_project(
        &broken,
        COOLDOWN_TY_FIXTURE,
        Some("def broken(:\n    pass\n"),
    )?;
    let plan = plan_json(h, &broken)?;
    ensure!(
        conflict_on_mentions(
            &plan,
            "tests/conftest.py",
            &["tests/conftest.py", "not valid Python"]
        ) && managed_after(&plan, "tests/conftest.py").is_none(),
        "syntax error must block without a conftest write: {plan}"
    );
    verify_conftest_refused(h, &broken, "u18-syntax-error")
}

/// Policy text raised by `forbid_monkeypatch`.
const POLICY_MESSAGE: &str = "test policy forbids the monkeypatch fixture";

fn case_u19_runtime_monkeypatch(h: &Harness) -> Result<()> {
    let (name, existing, _) = U18_LAYOUTS[0];
    let dir = h.repo("u19-runtime")?;
    write_pytest_project(&dir, COOLDOWN_TY_FIXTURE, Some(existing))?;
    apply_ok(h, &dir, name)?;
    let files = [
        (
            "test_clean.py",
            "from pathlib import Path\n\n\ndef test_clean(workdir: Path) -> None:\n    assert workdir.is_absolute()\n",
        ),
        (
            "test_direct.py",
            "import pytest\n\n\ndef test_direct(monkeypatch: pytest.MonkeyPatch) -> None:\n    assert monkeypatch is not None\n",
        ),
        (
            "test_transitive.py",
            "import pytest\n\n\n@pytest.fixture\ndef patched(monkeypatch: pytest.MonkeyPatch) -> pytest.MonkeyPatch:\n    return monkeypatch\n\n\ndef test_transitive(patched: pytest.MonkeyPatch) -> None:\n    assert patched is not None\n",
        ),
        (
            "test_dynamic.py",
            "import pytest\n\n\ndef test_dynamic(request: pytest.FixtureRequest) -> None:\n    assert request.getfixturevalue(\"monkeypatch\") is not None\n",
        ),
    ];
    for (file, body) in files {
        fs::write(dir.join("tests").join(file), body)?;
    }
    let (code, text) = locked_pytest(h, &dir, &["--version"])?;
    ensure!(
        code == Some(0) && text.contains(PYTEST_VERSION_LINE),
        "locked environment must run {PYTEST_VERSION_LINE}: {text}"
    );
    let (code, text) = locked_pytest(h, &dir, &["tests/test_clean.py"])?;
    ensure!(
        code == Some(0),
        "clean test must pass with the merged conftest.py (exit 0), got {code:?}: {text}"
    );
    for (file, expected) in [
        ("tests/test_direct.py", 4),
        ("tests/test_transitive.py", 4),
        ("tests/test_dynamic.py", 1),
    ] {
        let (code, text) = locked_pytest(h, &dir, &[file])?;
        ensure!(
            code == Some(expected) && text.contains(POLICY_MESSAGE),
            "{file}: monkeypatch use must stop pytest with exit {expected} and the policy message, got {code:?}: {text}"
        );
    }
    Ok(())
}
