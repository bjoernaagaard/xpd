//! Frozen boundary-table acceptance tests for the tach-retirement untangle rules (`SPEC.md`).

use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;
use tempfile::TempDir;

const PACKAGE_CYCLE_FILES: &[(&str, &str)] = &[
    (
        "pkg/__init__.py",
        "from pkg.alpha import A\nfrom pkg.gamma import G\n\n__all__ = [\"A\", \"G\"]\n",
    ),
    (
        "pkg/alpha/__init__.py",
        "from pkg.alpha.core import A\n\n__all__ = [\"A\"]\n",
    ),
    (
        "pkg/alpha/core.py",
        "from pkg.beta import B\n\n\nclass A:\n    base = B\n",
    ),
    (
        "pkg/beta/__init__.py",
        "from pkg.beta.core import B\n\n__all__ = [\"B\"]\n",
    ),
    (
        "pkg/beta/core.py",
        "class B:\n    def make(self) -> object:\n        from pkg.alpha import A\n\n        return A()\n",
    ),
    (
        "pkg/gamma/__init__.py",
        "from pkg.gamma.g import G\n\n__all__ = [\"G\"]\n",
    ),
    (
        "pkg/gamma/g.py",
        "def G() -> object:\n    from pkg import A\n\n    return A\n",
    ),
    (
        "pkg/delta/__init__.py",
        "from pkg.delta.d import D\n\n__all__ = [\"D\"]\n",
    ),
    (
        "pkg/delta/d.py",
        "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from pkg.epsilon import E\n\n\nclass D:\n    peer: \"E | None\" = None\n",
    ),
    (
        "pkg/epsilon/__init__.py",
        "from pkg.epsilon.e import E\n\n__all__ = [\"E\"]\n",
    ),
    (
        "pkg/epsilon/e.py",
        "from pkg.delta import D\n\n\nclass E:\n    peer = D\n",
    ),
    (
        "pkg/util.py",
        "def make_z() -> object:\n    from pkg.zeta import Z\n\n    return Z\n",
    ),
    (
        "pkg/zeta/__init__.py",
        "from pkg.zeta.z import Z\n\n__all__ = [\"Z\"]\n",
    ),
    (
        "pkg/zeta/z.py",
        "from pkg.util import make_z\n\n\nclass Z:\n    factory = make_z\n",
    ),
    (
        "pkg/m1.py",
        "def one() -> object:\n    from pkg.m2 import two\n\n    return two\n",
    ),
    (
        "pkg/m2.py",
        "def two() -> object:\n    from pkg.m1 import one\n\n    return one\n",
    ),
];

const FACADE_FILES: &[(&str, &str)] = &[
    (
        "pkg/curves/__init__.py",
        "from pkg.curves import registry\nfrom pkg.curves.steps import Steps\n\n__all__ = [\"Steps\", \"registry\"]\n",
    ),
    (
        "pkg/curves/steps.py",
        "class Steps:\n    pass\n\n\nclass Hidden:\n    pass\n",
    ),
    ("pkg/curves/registry.py", "NAMES: list[str] = []\n"),
    (
        "pkg/curves/_private.py",
        "def helper() -> int:\n    return 1\n",
    ),
    (
        "pkg/curves/internal_use.py",
        "from pkg.curves.steps import Steps\n\nLOCAL = Steps\n",
    ),
    (
        "pkg/dyn/__init__.py",
        "__all__ = [name for name in (\"X\",)]\nfrom pkg.dyn.x import X\n",
    ),
    ("pkg/dyn/x.py", "X = 1\n"),
    ("pkg/noall/__init__.py", ""),
    ("pkg/noall/y.py", "Y = 2\n"),
    (
        "pkg/adequacy/__init__.py",
        "from pkg.adequacy.margin import margin\n\n__all__ = [\"margin\"]\n",
    ),
    (
        "pkg/adequacy/margin.py",
        "from pkg.curves.steps import Steps\n\
         from pkg.curves.steps import Hidden\n\
         from pkg.curves import registry\n\
         from pkg.curves._private import helper\n\
         from pkg.curves import Steps as S2\n\
         from pkg.dyn.x import X\n\
         import pkg.noall.y\n\
         import pkg.curves.steps\n\
         \n\n\
         def margin() -> object:\n\
         \x20   return (Steps, Hidden, registry, helper, S2, X, pkg.noall.y.Y, pkg.curves.steps.Steps)\n",
    ),
    (
        "tests/test_margin.py",
        "from pkg.curves.steps import Steps\n\n\ndef test_steps() -> None:\n    assert Steps\n",
    ),
    (
        "experiments/run.py",
        "from pkg.curves.steps import Steps\n\nprint(Steps)\n",
    ),
];

const UNUSED_DEPENDENCY_PYPROJECT: &str = "[project]
name = \"demo\"
version = \"0.1.0\"
dependencies = [
  \"numpy>=2\",
  \"httpx>=0.29\",
  \"scikit-learn>=1.5\",
  \"pytest-thing>=1\",
  \"ghost>=1\",
  \"plugin-pkg>=1\",
  \"plotly>=6\",
  \"pandas>=2\",
]

[project.optional-dependencies]
fast = [\"polars>=1\"]
slow = [\"orjson>=3\"]
";

const UNUSED_DEPENDENCY_FILES: &[(&str, &str)] = &[
    ("pkg/__init__.py", ""),
    (
        "pkg/core.py",
        "import numpy as np\nimport pandas as pd\nimport polars as pl\nfrom sklearn.linear_model import Ridge\n\nMODELS = (np, pd, pl, Ridge)\n",
    ),
    ("pkg/plugins.py", "PLUGIN = \"plugin_pkg.loader\"\n"),
    (
        "tests/test_core.py",
        "import pytest_thing\n\n\ndef test_core() -> None:\n    assert pytest_thing\n",
    ),
];

/// Installed distributions as `(dist-info folder, file name, contents)`. `ghost` is absent.
const UNUSED_DEPENDENCY_VENV: &[(&str, &str, &str)] = &[
    ("numpy-2.5.5.dist-info", "top_level.txt", "numpy\n"),
    ("httpx-0.29.0.dist-info", "RECORD", "httpx/__init__.py,,\n"),
    (
        "scikit_learn-1.10.0.dist-info",
        "RECORD",
        "sklearn/__init__.py,,\nscikit_learn.libs/libgomp.so,,\n",
    ),
    (
        "pytest_thing-1.0.0.dist-info",
        "top_level.txt",
        "pytest_thing\n",
    ),
    (
        "plugin_pkg-1.0.0.dist-info",
        "top_level.txt",
        "plugin_pkg\n",
    ),
    (
        "plotly-7.1.0.dist-info",
        "top_level.txt",
        "plotly\n_plotly_utils\n",
    ),
    ("pandas-3.1.2.dist-info", "RECORD", "pandas/__init__.py,,\n"),
    (
        "matplotlib-3.11.0.dist-info",
        "top_level.txt",
        "matplotlib\n",
    ),
    ("polars-2.2.0.dist-info", "top_level.txt", "polars\n"),
    (
        "orjson-3.11.0.dist-info",
        "RECORD",
        "orjson/__init__.py,,\nTHIRD_PARTY_NOTICES.html,,\n",
    ),
];

fn write_files(root: &Path, files: &[(&str, &str)]) {
    for &(rel, content) in files {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent directories");
        }
        fs::write(&path, content).expect("write fixture file");
    }
}

fn workspace(pyproject: &str, files: &[(&str, &str)]) -> TempDir {
    let dir = TempDir::new().expect("create temp workspace");
    fs::write(dir.path().join("pyproject.toml"), pyproject).expect("write pyproject.toml");
    write_files(dir.path(), files);
    dir
}

fn run_check(root: &Path, args: &[&str]) -> Vec<Value> {
    let output = Command::new(env!("CARGO_BIN_EXE_xpd"))
        .current_dir(root)
        .env("XPD_NO_CACHE", "1")
        .env_remove("VIRTUAL_ENV")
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

fn rule_hits(issues: &[Value], rule: &str) -> Vec<(String, u64)> {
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

fn plan_kinds(issues: &[Value], rule: &str) -> Vec<String> {
    issues
        .iter()
        .filter(|i| i["package"].as_str() == Some("untangle") && i["rule"].as_str() == Some(rule))
        .map(|i| i["fix_plan"].as_str().unwrap_or("none").to_owned())
        .collect()
}

#[test]
fn package_cycle_boundary_table() {
    let dir = workspace(
        "[project]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        PACKAGE_CYCLE_FILES,
    );
    let issues = run_check(dir.path(), &["."]);
    let hits = rule_hits(&issues, "package-cycle");
    assert_eq!(
        hits,
        vec![
            ("pkg/alpha/core.py".to_owned(), 1),
            ("pkg/delta/d.py".to_owned(), 4),
            ("pkg/util.py".to_owned(), 2),
        ],
        "package-cycle boundary table mismatch: expected the deferred alpha/beta cycle, the \
         TYPE_CHECKING delta/epsilon cycle and the util/zeta cycle only, got {hits:?}"
    );
    let plans = plan_kinds(&issues, "package-cycle");
    assert!(
        plans.iter().all(|plan| plan == "refactor-brief"),
        "package-cycle boundary table mismatch: every finding needs a refactor-brief plan, got {plans:?}"
    );
}

#[test]
fn bypassed_package_facade_boundary_table() {
    let dir = workspace(
        "[project]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        FACADE_FILES,
    );
    let issues = run_check(dir.path(), &["."]);
    let hits = rule_hits(&issues, "bypassed-package-facade");
    assert_eq!(
        hits,
        vec![
            ("pkg/adequacy/margin.py".to_owned(), 1),
            ("pkg/adequacy/margin.py".to_owned(), 2),
            ("pkg/adequacy/margin.py".to_owned(), 8),
        ],
        "bypassed-package-facade boundary table mismatch: expected margin.py lines 1, 2 and 8 \
         only, got {hits:?}"
    );

    run_check(dir.path(), &[".", "--fix", "--unsafe-fixes"]);
    let fixed = fs::read_to_string(dir.path().join("pkg/adequacy/margin.py"))
        .expect("read fixed margin.py");
    let lines: Vec<&str> = fixed.lines().collect();
    assert_eq!(
        lines.first().copied(),
        Some("from pkg.curves import Steps"),
        "bypassed-package-facade boundary table mismatch: the exported symbol must be rewritten \
         to the facade import, got {fixed:?}"
    );
    assert_eq!(
        lines.get(1).copied(),
        Some("from pkg.curves.steps import Hidden"),
        "bypassed-package-facade boundary table mismatch: a symbol the facade does not export \
         must stay untouched, got {fixed:?}"
    );
}

#[test]
fn unused_dependency_boundary_table() {
    let dir = workspace(UNUSED_DEPENDENCY_PYPROJECT, UNUSED_DEPENDENCY_FILES);
    let site = dir.path().join(".venv/lib/python3.13/site-packages");
    for &(dist_info, name, contents) in UNUSED_DEPENDENCY_VENV {
        let folder = site.join(dist_info);
        fs::create_dir_all(&folder).expect("create dist-info folder");
        fs::write(folder.join(name), contents).expect("write dist-info file");
    }
    let expected = vec![
        ("pyproject.toml".to_owned(), 6),
        ("pyproject.toml".to_owned(), 8),
        ("pyproject.toml".to_owned(), 17),
    ];

    let issues = run_check(dir.path(), &["."]);
    let hits = rule_hits(&issues, "unused-dependency");
    assert_eq!(
        hits, expected,
        "unused-dependency boundary table mismatch: expected httpx (unused), pytest-thing \
         (tests only) and the orjson extra only, got {hits:?}"
    );
    let plans = plan_kinds(&issues, "unused-dependency");
    assert!(
        plans.iter().all(|plan| plan == "remove-project-dependency"),
        "unused-dependency boundary table mismatch: every finding needs a \
         remove-project-dependency plan, got {plans:?}"
    );

    let narrowed = run_check(dir.path(), &["pkg/plugins.py"]);
    let narrowed_hits = rule_hits(&narrowed, "unused-dependency");
    assert_eq!(
        narrowed_hits, expected,
        "unused-dependency boundary table mismatch: the used set must cover the whole project \
         when checking one file, got {narrowed_hits:?}"
    );

    fs::remove_dir_all(dir.path().join(".venv")).expect("remove venv");
    let silent = run_check(dir.path(), &["."]);
    let silent_hits = rule_hits(&silent, "unused-dependency");
    assert!(
        silent_hits.is_empty(),
        "unused-dependency boundary table mismatch: without a venv the rule must stay silent, \
         got {silent_hits:?}"
    );
}
