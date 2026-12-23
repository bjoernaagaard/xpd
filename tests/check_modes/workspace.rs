use super::{
    ROOT, advisory, answer, apply, check, file, json, plans, project, read, report, rows, write,
    xpd,
};
use std::path::Path;
use std::process::Command;

/// `untangle/default-argument` reports the same lines in `tests/test_app.py` whether the scan
/// names the project, its tests folder or the file alone.
#[test]
fn default_argument_scan_scope() {
    for (label, project, caller, sidecar, expected) in [
        (
            "indexed project method",
            r"class Game:
    def play(self, rounds=10): return rounds
",
            r"from pkg.model import Game
game = Game()
game.play(rounds=10)
",
            true,
            vec![],
        ),
        (
            "project method named like a library method",
            r"class Table:
    def sort_values(self, by, ascending=True): return by
",
            r#"import pandas as pd
from pkg.model import Table
table = Table()
table.sort_values("x", ascending=True)
"#,
            false,
            vec![],
        ),
        (
            "library method",
            r"class Table:
    def unrelated(self): return 1
",
            r#"import pandas as pd
frame = pd.DataFrame()
frame.sort_values("x", ascending=True)
"#,
            false,
            vec![3],
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, "pkg/__init__.py", "");
        write(root, "pkg/model.py", project);
        write(root, "tests/test_app.py", caller);
        write(root, "venv/pyvenv.cfg", "home = /usr/bin\n");
        write(
            root,
            "venv/lib/python3.13/site-packages/fake_pandas.py",
            "def sort_values(self, by, ascending=True): return by\n",
        );
        if sidecar {
            let out = xpd(root).args(["index", "pkg"]).output().unwrap();
            assert!(out.status.success(), "{label}: {out:?}");
        }
        for scope in [".", "tests", "tests/test_app.py"] {
            let data = report(
                xpd(root).args(["check", scope, "--rule", "untangle/default-argument"]),
                &[0],
            );
            assert_eq!(
                rows(&data, "issues")
                    .iter()
                    .map(|i| i["line"].as_i64().unwrap())
                    .collect::<Vec<_>>(),
                expected,
                "{label} under `{scope}`: {data}"
            );
        }
    }
}

#[test]
fn canonical_api_namespace_packages() {
    let import = "from scipy.stats import norm\n";
    let dir = project(
        r#"[tool.xpd.canonical-apis]
"scipy.stats.norm" = "billing.distributions.Normal"
"#,
        &[
            ("src/billing/sub/use.py", import),
            ("billing/sub/use.py", import),
            ("python/billing/sub/use.py", import),
            ("src/billing/distributions/helpers.py", import),
            ("tests/test_use.py", import),
            ("src/other/use.py", import),
            ("src/other/billing/use.py", import),
            ("lib/billing/__init__.py", ""),
            ("lib/billing/use.py", import),
        ],
    );
    let root = dir.path();
    for with_init in [false, true] {
        if with_init {
            write(root, "src/billing/__init__.py", "");
            write(root, "src/other/__init__.py", "");
        }
        let data = check(root, &[".", "--rule", "python/canonical-api"]);
        let mut files = rows(&data, "issues").iter().map(file).collect::<Vec<_>>();
        files.sort_unstable();
        assert_eq!(
            files,
            [
                "billing/sub/use.py",
                "lib/billing/use.py",
                "python/billing/sub/use.py",
                "src/billing/sub/use.py",
            ],
            "with_init={with_init}"
        );
    }

    let sub = root.join("src/billing/sub");
    let absolute = sub.join("use.py");
    let other = root.join("src/other");
    for (cwd, target) in [
        (root, "src/billing/sub/use.py"),
        (&sub, "use.py"),
        (root, absolute.to_str().unwrap()),
        (root, "src/other/../billing/sub/use.py"),
        (&other, "../billing/sub/use.py"),
        (&other, ".."),
    ] {
        let data = check(cwd, &[target, "--rule", "python/canonical-api"]);
        assert_eq!(rows(&data, "issues").len(), 1, "{cwd:?} {target:?}: {data}");
    }
}

#[test]
fn canonical_api_package_roots() {
    let import = "from scipy.stats import norm\n";
    for (package, init) in [
        ("src", "src/__init__.py"),
        ("python", "python/__init__.py"),
        ("billing", "billing/sub/__init__.py"),
    ] {
        let nested = format!("{package}/sub/use.py");
        let dir = project(
            &format!(
                "[tool.xpd.canonical-apis]\n\"scipy.stats.norm\" = \"{package}.distributions.Normal\"\n"
            ),
            &[
                (init, ""),
                (&nested, import),
                (&format!("{package}/distributions.py"), import),
            ],
        );
        let data = check(dir.path(), &[".", "--rule", "python/canonical-api"]);
        let files: Vec<_> = rows(&data, "issues").iter().map(file).collect();
        assert_eq!(files, [nested], "{init}");
    }
}

#[test]
fn workspace_apis() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "pkg/__init__.py",
        r"from .model import Model as Public
",
    );
    write(
        root,
        "pkg/model.py",
        r"class Model:
    def __init__(self, *, rate: float = 1.0): self.rate = rate
",
    );
    write(
        root,
        "callers/use.py",
        r"from pkg import Public as Predictor
x = Predictor(rate=1.0)
y = Predictor(rate=2.0)
def shadow(Predictor): return Predictor(rate=1.0)
",
    );
    let cached = || {
        let mut cmd = xpd(root);
        cmd.env("XPD_NO_CACHE", "0")
            .env("XPD_NO_EXTRA_INDEXES", "0");
        cmd
    };
    for (label, paths, expected) in [
        ("live facade", &["pkg", "callers"][..], vec![2]),
        ("no signatures", &["callers"], vec![]),
        ("new sidecar", &["callers"], vec![2]),
        ("live beats stale", &["pkg", "callers"], vec![3]),
    ] {
        if label == "new sidecar" {
            let out = cached().args(["index", "pkg"]).output().unwrap();
            assert!(out.status.success(), "{out:?}");
        }
        if label == "live beats stale" {
            write(
                root,
                "pkg/model.py",
                &read(root, "pkg/model.py").replace("1.0", "2.0"),
            );
        }
        let data = report(
            cached()
                .arg("check")
                .args(paths)
                .args(["--rule", "untangle/default-argument"]),
            &[0],
        );
        assert_eq!(
            rows(&data, "issues")
                .iter()
                .map(|i| i["line"].as_i64().unwrap())
                .collect::<Vec<_>>(),
            expected,
            "{label}: {data}"
        );
    }
    write(
        root,
        "pyproject.toml",
        r#"[tool.xpd.canonical-apis]
"ext.stats.norm" = "pkg.model.Model"
"#,
    );
    for (name, source, expected) in [
        (
            "direct",
            r"from ext.stats import other, norm as normal
normal()
",
            vec![1],
        ),
        (
            "module",
            r"from ext import stats as s
s.norm.pdf(x)
s.norm.cdf(x)
",
            vec![2],
        ),
        (
            "qualified",
            r"import ext.stats
ext.stats.norm()
",
            vec![2],
        ),
        (
            "shadow",
            r"import ext.stats as s
def f(s): return s.norm(x)
",
            vec![],
        ),
        (
            "other",
            r"from ext.linalg import norm
norm(x)
",
            vec![],
        ),
        (
            "model",
            r"from ext.stats import norm
",
            vec![],
        ),
    ] {
        let path = format!("pkg/{name}.py");
        write(root, &path, source);
        let data = report(
            xpd(root).arg("check").arg(root.join(path)).args([
                "--rule",
                "python/canonical-api",
                "--fail-on",
                "warning",
            ]),
            &[i32::from(!expected.is_empty())],
        );
        let issues = rows(&data, "issues");
        assert_eq!(
            issues
                .iter()
                .map(|i| i["line"].as_i64().unwrap())
                .collect::<Vec<_>>(),
            expected,
            "{name}: {data}"
        );
        if let Some(item) = issues.first() {
            advisory(item, "replace-node");
            assert!(
                item["message"]
                    .as_str()
                    .unwrap()
                    .contains("pkg.model.Model")
            );
        }
    }
    let helper = r"def validate(values):
    try:
        data = np.asarray(values)
    except (ValueError, TypeError, OverflowError) as error:
        raise ValueError('bad input') from error
    if data.dtype.kind not in 'iuf' or not np.isfinite(data).all():
        raise ValueError('finite inputs required')
    return np.asarray(data, dtype=np.float64)
";
    write(root, "pkg/first.py", helper);
    write(
        root,
        "pkg/second.py",
        &helper
            .replace("validate", "convert")
            .replace("data", "array"),
    );
    write(root, "pkg/third.py", &helper.replace("isfinite", "isnan"));
    let data = report(
        xpd(root).args(["check", "pkg", "--rule", super::DUPLICATE]),
        &[0],
    );
    let clone = super::only(&data, "issues");
    assert_eq!(rows(clone, "related").len(), 1);
    assert!(clone["message"].as_str().unwrap().contains("second.py"));
}

#[test]
fn workspace_modes() {
    let dir = project(
        r#"[project]
name = "wsdemo"
version = "0.1.0"
[tool.xpd]
style = "strict"
"#,
        &[],
    );
    let root = dir.path();
    let ws = root.join("untangle_demo");
    let source = Path::new(ROOT).join("samples/untangle");
    for entry in ignore::WalkBuilder::new(&source)
        .standard_filters(false)
        .build()
    {
        let entry = entry.unwrap();
        let path = entry.path();
        if path.is_file() {
            let dest = ws.join(path.strip_prefix(&source).unwrap());
            std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
            std::fs::copy(path, dest).unwrap();
        }
    }
    let target = ws.to_str().unwrap();
    let orphan = ws.join("orphan_util.py");
    check(root, &[target, "--fix"]);
    assert!(!read(&ws, "main.py").contains("ascending=True"));
    assert!(orphan.exists() && read(&ws, "main.py").contains("def unused_helper"));
    let data = check(root, &[target, "--fix", "--unsafe-fixes"]);
    assert!(orphan.exists() && read(&ws, "main.py").contains("def unused_helper"));
    assert!(
        ["cycle_a.py", "cycle_b.py"]
            .iter()
            .any(|f| read(&ws, f).contains("TYPE_CHECKING"))
    );
    for item in rows(&data, "issues") {
        assert!(
            matches!(
                item["rule"].as_str(),
                Some("orphaned-module" | "unreferenced")
            ),
            "{item}"
        );
    }
    let data = plans(root, target, "untangle");
    let required = ["untangle/orphaned-module", "untangle/unreferenced"];
    let items = rows(&data, "plans");
    for rule in required {
        assert!(items.iter().any(|p| p["rule"] == rule), "{data}");
    }
    let answers = items
        .iter()
        .filter(|p| required.contains(&p["rule"].as_str().unwrap()))
        .map(|p| answer(p, &json!({"confirm_delete": true})))
        .collect::<Vec<_>>();
    let out = apply(root, target, &["--rule", "untangle"], &answers);
    assert!(out.status.success(), "{out:?}");
    assert!(!orphan.exists() && !read(&ws, "main.py").contains("def unused_helper"));
}

#[test]
fn config_ref_preservation() {
    let dir = project(
        r#"[project]
name = "dagdemo"
version = "0.1.0"
[tool.dagster]
module_name = "pkg.definitions"
"#,
        &[
            (
                "workspace.yaml",
                r"load_from:
  - python_module: pkg.definitions
",
            ),
            (
                "pipelines.yml",
                r"loaders:
  - pkg.loaders:load_backfill
",
            ),
            ("pkg/__init__.py", ""),
            (
                "pkg/loaders.py",
                r"def load_backfill():
    return 1

def dead_fn():
    return 2
",
            ),
        ],
    );
    let root = dir.path();
    let constants = |prefix| {
        (0..15)
            .map(|i| format!("{prefix}{i} = {i}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    write(
        root,
        "pkg/definitions.py",
        &(constants('X')
            + r"
def defs():
    return 'pkg.loaders:load_backfill'
"),
    );
    write(root, "pkg/orphan.py", &(constants('Y') + "\n"));
    let data = check(root, &[root.to_str().unwrap(), "--fix", "--unsafe-fixes"]);
    assert!(root.join("pkg/definitions.py").exists() && root.join("pkg/orphan.py").exists());
    let loaders = read(root, "pkg/loaders.py");
    assert!(loaders.contains("def load_backfill") && loaders.contains("def dead_fn"));
    for item in rows(&data, "issues") {
        if item["rule"] == "orphaned-module" {
            assert!(!Path::new(file(item)).ends_with("definitions.py"), "{item}");
        }
        if item["rule"] == "unreferenced" {
            assert!(
                !item["message"].as_str().unwrap().contains("load_backfill"),
                "{item}"
            );
        }
    }
    let out = Command::new("uvx")
        .current_dir(root)
        .args([
            "ruff==0.17.7",
            "check",
            "--select",
            "F821",
            "--output-format",
            "json",
        ])
        .arg(root.join("pkg"))
        .output()
        .unwrap();
    assert!(matches!(out.status.code(), Some(0 | 1)), "{out:?}");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap(),
        json!([])
    );
}

#[test]
fn source_derived_name_matching() {
    let dir = project(
        r#"[project]
name = "demo"
version = "0.1.0"

[tool.xpd.references]
name-paths = ["src"]
surname-directory = "papers"
banned-words = ["robustperiod", "webel", "white"]
allowed-names = ["white", "storti_allowed"]
"#,
        &[
            ("papers/storti2021nonparametric/paper.py", ""),
            (
                "src/demo/clearing.py",
                r"def price_distortion(stochastic, deterministic):
    return stochastic - deterministic


def storti_weights(n):
    return [1.0 / n] * n


def storti_allowed(n):
    return [1.0 / n] * n


class RobustPeriodOptions:
    pass


def webelfit(x):
    return x


def white_noise(x):
    return x
",
            ),
        ],
    );
    let data = check(dir.path(), &["src", "--rule", "python/source-derived-name"]);
    for (name, expected) in [
        ("storti_weights", true),
        ("RobustPeriodOptions", true),
        ("price_distortion", false),
        ("webelfit", false),
        ("white_noise", false),
        ("storti_allowed", false),
    ] {
        assert_eq!(
            rows(&data, "issues").iter().any(|i| i["message"]
                .as_str()
                .unwrap()
                .contains(&format!("`{name}`"))),
            expected,
            "{name}: {data}"
        );
    }
}

#[test]
fn default_argument_nested_call() {
    let dir = project(
        r#"[project]
name = "defaultdemo"
version = "0.1.0"
dependencies = ["numpy"]
"#,
        &[(
            "nested.py",
            r"import numpy as np


def column_sum(terms):
    return np.sum(np.stack(terms, axis=0), axis=0)


def stacked(terms):
    return np.stack(terms, axis=0)


print(column_sum([[1.0], [2.0]]), stacked([[1.0], [2.0]]))
",
        )],
    );
    for _ in 0..2 {
        check(dir.path(), &[".", "--fix", "--unsafe-fixes"]);
    }
    let text = read(dir.path(), "nested.py");
    assert!(
        text.contains("np.sum(np.stack(terms, axis=0), axis=0)")
            && text.contains("return np.stack(terms)\n"),
        "{text}"
    );
}

#[test]
fn workbench_regression_guards() {
    let dir = project(
        r#"[project]
name = "guarddemo"
version = "0.1.0"
"#,
        &[],
    );
    let root = dir.path();
    for (name, body, rule, kept, fixed) in [
        (
            "dates.py",
            r#"import pandas as pd
import polars as pl


def is_date_polars(col: pl.Series) -> bool:
    return col.dt.date().is_in([])


def pandas_days(df: pd.DataFrame):
    return df["time"].dt.date
"#,
            "pandas/object-dates",
            "col.dt.date().is_in([])",
            "df[\"time\"].dt.normalize()",
        ),
        (
            "mod.py",
            r"import dspy


class BaseModule:
    def __call__(self, *args, **kwargs):
        return self.forward(*args, **kwargs)

    def run(self, q):
        return self.respond.forward(question=q)
",
            "dspy/direct-forward-call",
            "return self.forward(*args, **kwargs)",
            "return self.respond(question=q)",
        ),
    ] {
        write(root, name, body);
        check(
            root,
            &[
                root.join(name).to_str().unwrap(),
                "--rule",
                rule,
                "--fix",
                "--unsafe-fixes",
            ],
        );
        let text = read(root, name);
        assert!(text.contains(kept) && text.contains(fixed), "{text}");
    }
}

#[test]
fn ttest_constant_sample_skips_tests_but_checks_src() {
    let dir = project(
        r#"[project]
name = "ttestdemo"
version = "0.1.0"
dependencies = ["scipy"]
"#,
        &[
            (
                "src/ttestdemo/stats.py",
                r"from scipy import stats


def compare(a, b):
    return stats.ttest_ind(a, b)
",
            ),
            (
                "tests/test_stats.py",
                r"from scipy import stats


def test_compare(a, b):
    return stats.ttest_ind(a, b)
",
            ),
            (
                "tests/conftest.py",
                r"from scipy import stats


def helper(a, b):
    return stats.ttest_rel(a, b)
",
            ),
        ],
    );
    let root = dir.path();
    let data = check(root, &[".", "--rule", "scipy/ttest-constant-sample"]);
    let files: Vec<&str> = rows(&data, "issues")
        .iter()
        .map(|i| i["file"].as_str().unwrap())
        .collect();
    assert_eq!(files, vec!["./src/ttestdemo/stats.py"], "{data}");
    let tests_only = check(root, &["tests", "--rule", "scipy/ttest-constant-sample"]);
    assert!(rows(&tests_only, "issues").is_empty(), "{tests_only}");
}
