//! Frozen boundary-table acceptance tests for the tach-retirement untangle rules.

use std::fs;

use serde_json::Value;
use tempfile::TempDir;

use super::untangle_common::{rule_hits, run_check, write_files};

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

fn workspace(pyproject: &str, files: &[(&str, &str)]) -> TempDir {
    let dir = TempDir::new().expect("create temp workspace");
    fs::write(dir.path().join("pyproject.toml"), pyproject).expect("write pyproject.toml");
    write_files(dir.path(), files);
    dir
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
    let issues = run_check(dir.path(), &["."], None);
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
        plans.iter().all(|plan| plan == "replace-node"),
        "package-cycle boundary table mismatch: every finding needs a replace-node plan, got {plans:?}"
    );
}

#[test]
fn bypassed_package_facade_boundary_table() {
    let dir = workspace(
        "[project]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        FACADE_FILES,
    );
    let issues = run_check(dir.path(), &["."], None);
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

    run_check(dir.path(), &[".", "--fix", "--unsafe-fixes"], None);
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
