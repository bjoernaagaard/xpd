use std::fs;
use std::path::Path;

use serde_json::{Value, json};

use super::{apply, checked, commit, python, report, write, xpd};

const SOURCE: &str = r#"import dspy
import pandas as pd

class Runner(dspy.Module):
    def __init__(self):
        self.predict = dspy.Predict("a -> b")
        self.bridge = BridgeRuntime()

    def run(self, value):
        self.predict.forward(a=value)
        return self.bridge.forward(value)

def render(spec):
    if spec.get("three_d") or spec.get("pattern") or spec.get("animate"):
        return min(spec["x"]), max(spec["x"])
    return [(x,y) for x,y in zip(spec["cats"],spec["values"],strict=True)]

def rows(cols):
    return [{"value": str(row["x"])} for row in pd.DataFrame(cols).to_dict("records")]

def labels(months):
    rows = []
    for record in months.to_dict("records"):
        zone = str(record["zone"])
        rows.append(
            (
                zone,
                float(record["price"]),
            )
        )
    return rows

def scored(df: pd.DataFrame):
    return min(df["x"]), [x*y for x,y in zip(df["x"],df["y"])]
"#;
const BUFFERS: &str = r"def make_buffer(length):
    return [0] * length
def buffers(n):
    return [make_buffer(n), make_buffer(n)]
def collect_buffers(n):
    return [make_buffer(2) for _ in range(n)]
for build in (buffers, collect_buffers):
    left,right=build(2)
    left[0]=9
    assert right[0]==0
";
const RENAME_BOUNDARIES: &[(&str, &str)] = &[
    (
        "lambda default",
        r"reader = lambda x, load=load: load(x)
assert reader(2) == 3",
    ),
    (
        "outer iterable",
        "assert [load for load in [load(2)]] == [3]",
    ),
    (
        "class namespace",
        r"class Reader:
    load = staticmethod(load)
assert Reader.load(2) == 3",
    ),
    (
        "conditional binding",
        r"if True:
    load_orders = None
assert load(2) == 3",
    ),
    ("builtin read", "assert open is not load and load(2) == 3"),
    ("plain prose", "assert load(2) == 3"),
    ("config target", "assert load(2) == 3"),
    ("notebook", "assert load(2) == 3"),
    (
        "batch collision",
        r"from pkg.orders import save
assert (load(2), save(2)) == (3, 1)",
    ),
];

fn plans(root: &Path, rule: &str) -> Vec<Value> {
    let data = checked(xpd(root).args(["plan", ".", "--rule", rule, "--format", "json"]));
    let mut result: Value = serde_json::from_str(&data).unwrap();
    serde_json::from_value(result["plans"].take()).unwrap()
}

fn answer(plan: &Value, params: &Value) -> Value {
    json!({"plan_id": plan["plan_id"], "file_sha256": plan["file_sha256"], "params": params})
}

#[test]
fn rename_preserves_callers_or_refuses_atomically() {
    let rule = "python/generic-verb-name";
    for &(label, body) in RENAME_BOUNDARIES {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let client = format!("from pkg.orders import load\n{body}\n");
        let mut files = vec![
            (
                "pyproject.toml",
                "[project]\nname=\"example\"\nversion=\"1\"\n",
            ),
            ("pkg/__init__.py", ""),
            ("pkg/orders.py", "def load(x):\n    return x + 1\n"),
            ("pkg/client.py", &client),
        ];
        match label {
            "batch collision" => {
                files[2].1 = "def load(x):\n    return x + 1\n\ndef save(x):\n    return x - 1\n";
            }
            "plain prose" => files.push(("README.md", "Use this package to load orders.\n")),
            "config target" => files.push(("conf/train.yaml", "_target_: pkg.orders.load\n")),
            "notebook" => files.push((
                "notes/demo.ipynb",
                r#"{"cells":[{"cell_type":"code","source":["from pkg.orders import load"]}]}"#,
            )),
            _ => {}
        }
        for &(name, text) in &files {
            write(root, name, text);
        }
        python(root, &["-m", "pkg.client"]);
        let planned = plans(root, rule);
        assert_eq!(
            planned.len(),
            if label == "batch collision" { 2 } else { 1 },
            "{label}"
        );
        let target = if label == "builtin read" {
            "open"
        } else {
            "load_orders"
        };
        let answers: Vec<_> = planned
            .iter()
            .map(|plan| answer(plan, &json!({"new_name":target})))
            .collect();
        let result = apply(root, rule, &json!({"answers":answers}));
        if result.status.success() {
            assert!(
                !matches!(
                    label,
                    "batch collision"
                        | "config target"
                        | "notebook"
                        | "builtin read"
                        | "conditional binding"
                ),
                "{label}: unsafe rename"
            );
            python(root, &["-m", "pkg.client"]);
        } else {
            assert_ne!(label, "plain prose", "{result:?}");
            for (name, text) in files {
                assert_eq!(
                    fs::read_to_string(root.join(name)).unwrap(),
                    text,
                    "{label}: partial write to {name}"
                );
            }
        }
    }
}

#[test]
fn shared_import_has_one_executable_plan() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "pkg/_impl.py",
        "def total(): return 100\ndef price(): return 3\n",
    );
    write(
        root,
        "pkg/__init__.py",
        "from ._impl import total, price\n__all__ = [\"total\", \"price\"]\n",
    );
    write(
        root,
        "app.py",
        "from pkg._impl import total, price\nassert (total(), price()) == (100, 3)\n",
    );
    let rule = "untangle/private-import-reexport";
    let planned = plans(root, rule);
    assert_eq!(planned.len(), 1);
    let plan = &planned[0];
    let params = &plan["candidates"].as_array().unwrap()[0];
    let result = apply(root, rule, &json!({"answers":[answer(plan, params)]}));
    assert!(result.status.success(), "{result:?}");
    python(root, &["app.py"]);
    assert!(
        !fs::read_to_string(root.join("app.py"))
            .unwrap()
            .contains("pkg._impl")
    );
}

#[test]
fn snapshots_rendered_plans_and_python_edits() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let run = |args: &[&str]| report(xpd(root).args(args));
    write(root, "cases.py", SOURCE);
    write(root, "buffers.py", BUFFERS);
    write(
        root,
        "scale.py",
        "from sklearn.model_selection import train_test_split, cross_val_score\nfrom sklearn.preprocessing import StandardScaler\nscaler=StandardScaler()\nX_scaled=scaler.fit_transform(X)\ntrain_test_split(X_scaled)\nX_imp=imputer.fit_transform(X)\ncross_val_score(model,X_imp,y)\n",
    );
    write(root, "catalog.yml", "tool: py/data_facts.py\n");
    let columns = (0..12)
        .map(|i| format!("COLUMN_{i} = {i}\n"))
        .collect::<Vec<_>>()
        .concat();
    write(root, "py/data_facts.py", &columns);
    write(
        root,
        "py/other.py",
        "def measure_groups(data):\n    return data\n",
    );
    commit(root);
    let comparison = &run(&["audit", "py", "--since", "HEAD"])["check"];
    for field in ["new", "resolved"] {
        assert_eq!(
            comparison[field], 0,
            "external catalog reference: {comparison}"
        );
    }
    assert_eq!(
        run(&["audit", "scale.py", "--since", "HEAD"])["regression"],
        false
    );
    assert!(
        !run(&[
            "check",
            "scale.py",
            "--rule",
            "sklearn/scaler-fit-before-split"
        ])["issues"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    write(
        root,
        "groups.py",
        r"def flatten(groups: list[list[int]]) -> list[int]:
    return [point for group in groups for point in group]

def filtered(groups):
    return [point for group in groups for point in group if point > 0]

for groups, expected in [([], []), ([[], []], []), ([[3, 3], [], [-1, 2]], [3, 3, -1, 2])]:
    assert flatten(groups) == expected
assert filtered([[1, -1], [], [2]]) == [1, 2]
",
    );
    write(
        root,
        "pyproject.toml",
        "[project]\nname=\"test\"\ndependencies=[\"pandas\",\"matplotlib\"]\n",
    );
    for package in ["pandas-2.2", "matplotlib-3.10"] {
        fs::create_dir_all(root.join(format!(
            ".venv/lib/python3.13/site-packages/{package}.dist-info"
        )))
        .unwrap();
    }
    let rendered = checked(xpd(root).args([
        "check",
        ".",
        "--rule",
        "pandas/missing-plotly",
        "--format",
        "text",
    ]));
    assert!(
        rendered.contains("info [pandas/missing-plotly] [plan]"),
        "{rendered}"
    );
    run(&[
        "check",
        "groups.py",
        "--rule",
        "python/comprehension-two-fors",
        "--fix",
        "--unsafe-fixes",
    ]);
    assert!(
        fs::read_to_string(root.join("groups.py"))
            .unwrap()
            .contains("points.extend(group)")
    );
    python(root, &["groups.py"]);
    let counts = [
        ("dspy/direct-forward-call", 1),
        ("pandas/builtin-on-column", 1),
        ("pandas/zip-over-columns", 1),
        ("pandas/row-loop", 0),
        ("python/dual-key-fallback", 0),
    ];
    let mut args = vec!["check", "cases.py"];
    for (name, _) in counts {
        args.extend(["--rule", name]);
    }
    let issues = run(&args);
    for (name, count) in counts {
        let (pack, rule) = name.split_once('/').unwrap();
        assert_eq!(
            issues["issues"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|i| i["package"] == pack && i["rule"] == rule)
                .count(),
            count,
            "{name}"
        );
    }
    args.extend(["--fix", "--unsafe-fixes"]);
    run(&args);
    let fixed = fs::read_to_string(root.join("cases.py")).unwrap();
    for code in [
        "self.predict(a=value)",
        "self.bridge.forward(value)",
        "spec.get(\"pattern\")",
        "min(spec[\"x\"])",
    ] {
        assert!(fixed.contains(code), "lost {code}");
    }
    run(&[
        "check",
        "buffers.py",
        "--rule",
        "optimize",
        "--fix",
        "--unsafe-fixes",
    ]);
    python(root, &["buffers.py"]);
    let catalog = run(&["catalog", "--builtin"]);
    let missing: Vec<_> = catalog
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| {
            i["package"] == "pandas"
                && i["severity"] == "info"
                && i["rule"].as_str().unwrap().starts_with("missing-")
        })
        .collect();
    assert_eq!(missing.len(), 4);
    assert!(missing.iter().all(|i| i["remediation"] == "plan"));
}
