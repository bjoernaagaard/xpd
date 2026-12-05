//! Pytest hardening, structural `conftest.py`, multi-testpaths, single-TOML, and AST test-sleep oracles (U16-U25).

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
        (
            "pytest_u25_single_toml_and_test_sleep_ast",
            case_u25_single_toml_and_test_sleep_ast,
        ),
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
        expected: &["e2e/conftest.py", "tests/conftest.py"],
    },
    TestpathsCase {
        name: "u24-b-nested",
        testpaths: &["tests/e2e", "./tests/", "tests"],
        extra_dirs: &["tests/e2e"],
        expected: &["tests/conftest.py"],
    },
    TestpathsCase {
        name: "u24-c-missing",
        testpaths: &["tests", "nonexistent"],
        extra_dirs: &[],
        expected: &["tests/conftest.py"],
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

fn case_u25_single_toml_and_test_sleep_ast(h: &Harness) -> Result<()> {
    let (code, text) = ruff(h, &h.scratch, &["--version"])?;
    ensure!(
        code == Some(0) && text.trim() == RUFF_VERSION_LINE,
        "oracle requires {RUFF_VERSION_LINE}, got {text}"
    );
    verify_standalone_configs_blocked(h)?;
    verify_single_toml_convergence_and_ruff_inheritance(h)?;
    verify_ast_test_sleep_scanner(h)
}

/// Every standalone `ruff.toml`, `.ruff.toml`, or `ty.toml` anywhere in a repo must block.
const STANDALONE_CONFIG_CASES: [(&str, &str, &str); 6] = [
    ("root-ruff", "ruff.toml", "ruff:standalone-config"),
    ("root-dot-ruff", ".ruff.toml", "ruff:standalone-config"),
    ("root-ty", "ty.toml", "ty:standalone-config"),
    ("tests-ruff", "tests/ruff.toml", "ruff:standalone-config"),
    (
        "nested-ruff",
        "pkg/tests/ruff.toml",
        "ruff:standalone-config",
    ),
    ("nested-ty", "sub/ty.toml", "ty:standalone-config"),
];

fn verify_standalone_configs_blocked(h: &Harness) -> Result<()> {
    for (label, rel, expected_id) in STANDALONE_CONFIG_CASES {
        let dir = h.repo(&format!("u25-standalone-{label}"))?;
        write_pytest_project(&dir, COOLDOWN_TY_FIXTURE, None)?;
        let config_path = dir.join(rel);
        if let Some(parent) = config_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let payload = "line-length = 88\n";
        fs::write(&config_path, payload)?;
        let before_pyproject = fs::read_to_string(dir.join("pyproject.toml"))?;

        let check = xpd_json(h, &dir, &["doctor", "--check", "--format", "json"], 1)?;
        ensure!(
            has_blocking_conflict_on(&check, rel)
                && conflict_on_mentions(&check, rel, &[expected_id, rel]),
            "{label}: `{rel}` must raise blocking `{expected_id}`, got {check}"
        );
        let apply = xpd_json(h, &dir, &["doctor", "--apply", "--format", "json"], 1)?;
        ensure!(
            apply["stage"].as_str() == Some("failed"),
            "{label}: `--apply` must fail before writing when `{rel}` exists, got {apply}"
        );
        ensure!(
            fs::read_to_string(dir.join("pyproject.toml"))? == before_pyproject
                && fs::read_to_string(&config_path)? == payload,
            "{label}: refused `--apply` must leave files byte-identical"
        );
    }

    let ignored = h.repo("u25-gitignored-ruff")?;
    write_pytest_project(&ignored, COOLDOWN_TY_FIXTURE, None)?;
    fs::write(ignored.join(".gitignore"), "scratch/\n")?;
    fs::create_dir_all(ignored.join("scratch"))?;
    fs::write(ignored.join("scratch/ruff.toml"), "line-length = 88\n")?;
    let plan = plan_json(h, &ignored)?;
    ensure!(
        !has_blocking_conflict_on(&plan, "scratch/ruff.toml"),
        "gitignored scratch/ruff.toml must not trigger ruff:standalone-config: {plan}"
    );
    Ok(())
}

/// Finds any standalone `ruff.toml`, `.ruff.toml`, or `ty.toml` anywhere under `dir`.
fn find_forbidden_tomls(dir: &Path) -> Result<Vec<String>> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        for entry in fs::read_dir(&cur)? {
            let entry = entry?;
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.file_type()?.is_dir() {
                if !matches!(name.as_str(), ".git" | ".venv" | "__pycache__") {
                    stack.push(path);
                }
            } else if matches!(name.as_str(), "ruff.toml" | ".ruff.toml" | "ty.toml") {
                let rel = path.strip_prefix(dir).unwrap_or(&path);
                found.push(rel.display().to_string());
            }
        }
    }
    found.sort();
    Ok(found)
}

fn verify_single_toml_convergence_and_ruff_inheritance(h: &Harness) -> Result<()> {
    let dir = h.repo("u25-single-toml")?;
    let abs_root = h.scratch.join("u25-absolute-src");
    fs::create_dir_all(abs_root.join("absmod"))?;
    fs::write(abs_root.join("absmod/__init__.py"), "")?;
    let abs_text = abs_root.canonicalize()?.display().to_string();
    let testpaths = ["tests", "pkg/tests/e2e"];
    write_pytest_project(
        &dir,
        &format!(
            "{COOLDOWN_TY_FIXTURE}\n[tool.pytest]\ntestpaths = {}\n\n[tool.ruff]\nsrc = [\"src\", \"{abs_text}\", \"pkgs/*\"]\n\n[tool.ruff.lint.flake8-tidy-imports.banned-api]\n\"requests\".msg = \"Use httpx instead.\"\n",
            toml_str_array(&testpaths)
        ),
        None,
    )?;
    fs::create_dir_all(dir.join("pkgs/alpha/alphapkg"))?;
    fs::write(dir.join("pkgs/alpha/alphapkg/__init__.py"), "")?;
    fs::create_dir_all(dir.join("tools"))?;
    fs::write(dir.join("tools/probe.py"), "assert True\n")?;
    fs::write(dir.join("tests/helpers.py"), "assert True\n")?;
    fs::create_dir_all(dir.join("pkg/tests/e2e"))?;
    fs::write(
        dir.join("pkg/tests/e2e/test_order.py"),
        "import pytest\n\nimport absmod\nimport alphapkg\nimport demo\n",
    )?;
    apply_ok(h, &dir, "u25-single-toml")?;

    let extra_tomls = find_forbidden_tomls(&dir)?;
    ensure!(
        extra_tomls.is_empty(),
        "single-TOML apply must leave zero ruff.toml/.ruff.toml/ty.toml, found {extra_tomls:?}"
    );
    let canonical = dir.canonicalize()?;
    let expected = vec![
        canonical.join("src").display().to_string(),
        abs_text,
        canonical.join("pkgs/alpha").display().to_string(),
    ];
    for file in [
        "src/demo/__init__.py",
        "tests/helpers.py",
        "pkg/tests/e2e/test_order.py",
    ] {
        let roots = ruff_src_roots(h, &dir, file)?;
        ensure!(
            roots == expected,
            "{file}: resolved src {roots:?} != {expected:?}"
        );
    }
    let order = ruff_select(h, &dir, "I001", "pkg/tests/e2e/test_order.py")?;
    ensure!(
        order.code == Some(0) && order.codes.is_empty(),
        "nested test file must inherit root src for I001: {:?}",
        order.codes
    );
    let helpers = ruff_select(h, &dir, "S101,INP001", "tests/helpers.py")?;
    ensure!(
        helpers.code == Some(0) && helpers.codes.is_empty(),
        "root test ignores must apply to tests/helpers.py: {:?}",
        helpers.codes
    );
    let probe = ruff_select(h, &dir, "S101,INP001", "tools/probe.py")?;
    ensure!(
        probe.code == Some(1)
            && probe.codes.iter().any(|c| c == "S101")
            && probe.codes.iter().any(|c| c == "INP001"),
        "tools/probe.py must still raise S101 and INP001: {:?}",
        probe.codes
    );
    fs::write(
        dir.join("tests/test_requests.py"),
        "import requests\n\n\ndef test_req() -> None:\n    requests.get(\"https://example.com\", timeout=1)\n",
    )?;
    let banned = ruff_select(h, &dir, "TID251", "tests/test_requests.py")?;
    ensure!(
        banned.code == Some(1)
            && banned.codes == ["TID251"]
            && banned.messages.contains("Use httpx instead."),
        "root pyproject.toml banned-api must still ban requests inside tests without tests/ruff.toml: {:?}\n{}",
        banned.codes,
        banned.messages
    );
    Ok(())
}

/// Test file exercising direct, aliased, `from ... import`, and parenthesized test sleep bans.
const SLEEP_VIOLATIONS: &str = "\
import time
import time as clock
from asyncio import sleep
from anyio import sleep as snooze
from trio import (
    lowlevel,
    sleep as trio_sleep,
)


def test_bad() -> None:
    _ = lowlevel
    time.sleep(0.1)
    clock.sleep(0.2)
    _ = (sleep, snooze, trio_sleep)
";

/// Controls that mention `sleep` safely in strings, comments, non-sleep attrs, or unrelated objects.
const SLEEP_CONTROLS: &str = "\
import time


class FakeClock:
    def sleep(self, seconds: float) -> float:
        return seconds


def test_controls() -> None:
    # time.sleep(1) asyncio.sleep(1)
    note = \"time.sleep(1) and trio.sleep(1)\"
    fake = FakeClock()
    assert fake.sleep(1.0) == 1.0
    assert time.monotonic() >= 0.0
    assert note
";

fn verify_ast_test_sleep_scanner(h: &Harness) -> Result<()> {
    let dir = h.repo("u25-ast-sleep")?;
    write_pytest_project(&dir, COOLDOWN_TY_FIXTURE, None)?;
    apply_ok(h, &dir, "u25-ast-sleep")?;

    fs::write(
        dir.join("src/demo/sleepy.py"),
        "import time\n\n\ndef pause() -> None:\n    time.sleep(0.01)\n",
    )?;
    fs::write(dir.join("tests/test_controls.py"), SLEEP_CONTROLS)?;
    xpd_json(h, &dir, &["doctor", "--check", "--format", "json"], 0)?;

    fs::write(dir.join("tests/test_bad.py"), SLEEP_VIOLATIONS)?;
    let check = xpd_json(h, &dir, &["doctor", "--check", "--format", "json"], 1)?;
    for needle in [
        "pytest:forbid-test-sleep:time.sleep: tests/test_bad.py:13:",
        "pytest:forbid-test-sleep:time.sleep: tests/test_bad.py:14:",
        "pytest:forbid-test-sleep:asyncio.sleep: tests/test_bad.py:3:",
        "pytest:forbid-test-sleep:anyio.sleep: tests/test_bad.py:4:",
        "pytest:forbid-test-sleep:trio.sleep: tests/test_bad.py:7:",
    ] {
        ensure!(
            conflict_on_mentions(&check, "tests/test_bad.py", &[needle]),
            "AST sleep scanner must report `{needle}`, got {check}"
        );
    }

    fs::write(
        dir.join("tests/test_other.py"),
        "import time\n\n\ndef test_other() -> None:\n    time.sleep(0.1)\n",
    )?;
    fs::remove_file(dir.join("tests/test_bad.py"))?;
    fs::write(
        dir.join("tests/test_waived.py"),
        "import time\n\n\ndef test_waived() -> None:\n    time.sleep(0.1)\n",
    )?;
    let mut pyproject = fs::read_to_string(dir.join("pyproject.toml"))?;
    pyproject.push_str(
        "\n[[tool.xpd.doctor.waivers]]\nid = \"pytest:forbid-test-sleep:time.sleep\"\nreason = \"scoped fixture\"\nfiles = [\"tests/test_waived.py\"]\n",
    );
    fs::write(dir.join("pyproject.toml"), &pyproject)?;
    let scoped = xpd_json(h, &dir, &["doctor", "--check", "--format", "json"], 1)?;
    ensure!(
        has_blocking_conflict_on(&scoped, "tests/test_other.py")
            && !has_blocking_conflict_on(&scoped, "tests/test_waived.py"),
        "scoped waiver must waive tests/test_waived.py while keeping tests/test_other.py blocking: {scoped}"
    );
    fs::remove_file(dir.join("tests/test_other.py"))?;
    xpd_json(h, &dir, &["doctor", "--check", "--format", "json"], 0)?;
    Ok(())
}

/// Realistic existing `tests/conftest.py` layouts and the import block each must converge to.
const U18_LAYOUTS: [(&str, &str, &str); 6] = [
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
    (
        "u18-scikit-power-style",
        "\"\"\"Hypothesis profiles for routine checks.\"\"\"\n\nfrom __future__ import annotations\n\nimport importlib.util\nfrom functools import cache\nfrom pathlib import Path\nfrom typing import TYPE_CHECKING\n\nimport pytest\n\nif TYPE_CHECKING:\n    from types import ModuleType\n\n\n@cache\ndef load_ref(name: str) -> ModuleType | None:\n    spec = importlib.util.find_spec(name)\n    return None if spec is None else None\n\n\ndef data_root() -> Path:\n    return Path(__file__).resolve().parent\n",
        "\"\"\"Hypothesis profiles for routine checks.\"\"\"\n\nfrom __future__ import annotations\n\nimport importlib.util\nfrom functools import cache\nfrom pathlib import Path\nfrom typing import TYPE_CHECKING, NoReturn\n\nimport pytest\n",
    ),
    (
        "u18-typing-wrap-over-line-length",
        "from typing import Annotated, AsyncGenerator, AsyncIterator, Callable, Concatenate, Final, Iterator\n\nimport pytest\n\nKind = Annotated[int, \"k\"]\nFn = Callable[Concatenate[int, ...], int]\nLIMIT: Final[int] = 1\n\n\ndef seq() -> Iterator[int]:\n    yield LIMIT\n\n\nasync def aseq() -> AsyncIterator[int]:\n    yield LIMIT\n\n\nasync def agen() -> AsyncGenerator[int]:\n    yield LIMIT\n",
        "from typing import (\n    Annotated,\n    AsyncGenerator,\n    AsyncIterator,\n    Callable,\n    Concatenate,\n    Final,\n    Iterator,\n    NoReturn,\n)\n\nimport pytest\n",
    ),
];

/// Adversarial `conftest.py` inputs that doctor must reject cleanly without modifying.
const U18_CONFLICT_LAYOUTS: [(&str, &str, &str); 3] = [
    (
        "u18-syntax-error",
        "def broken(:\n    pass\n",
        "not valid Python",
    ),
    (
        "u18-commented-typing",
        "from typing import (\n    Iterator,  # keep inline note\n)\n\nimport pytest\n\n\ndef seq() -> Iterator[int]:\n    yield 1\n",
        "commented `from typing import`",
    ),
    (
        "u18-imports-after-code",
        "VALUE = 1\nfrom typing import Iterator\n\n\ndef seq() -> Iterator[int]:\n    yield VALUE\n",
        "top-level imports after executable code",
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
        let (fmt_code, fmt_out) = ruff(h, &dir, &["format", "--check", "tests/conftest.py"])?;
        ensure!(
            fmt_code == Some(0),
            "{name}: merged conftest.py must pass `ruff format --check`: {fmt_out}\n{merged}"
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
            "{name}: merged conftest.py must converge idempotently with zero guard drift: {plan}"
        );
    }

    for (name, source, expected_reason) in U18_CONFLICT_LAYOUTS {
        let dir = h.repo(name)?;
        write_pytest_project(&dir, COOLDOWN_TY_FIXTURE, Some(source))?;
        let plan = plan_json(h, &dir)?;
        ensure!(
            conflict_on_mentions(
                &plan,
                "tests/conftest.py",
                &["tests/conftest.py", expected_reason]
            ) && managed_after(&plan, "tests/conftest.py").is_none(),
            "{name}: must block mentioning `{expected_reason}` without a conftest write: {plan}"
        );
        verify_conftest_refused(h, &dir, name)?;
    }
    Ok(())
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
