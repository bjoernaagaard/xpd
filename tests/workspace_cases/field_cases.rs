use std::fs;
use std::path::Path;

use serde_json::{Value, json};

use super::{apply, checked, python, report, write, xpd};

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
const PASSING_RENAME_BOUNDARIES: &[(&str, &str)] = &[
    (
        "c_lambda",
        r"reader = lambda x, load=load: load(x)
assert reader(2) == 3",
    ),
    ("c_iter", "assert [load for load in [load(2)]] == [3]"),
    ("c_prose", "assert load(2) == 3"),
];
const REFUSAL_RENAME_BOUNDARIES: &[(&str, &str)] = &[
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
    {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for (name, text) in [
            (
                "pyproject.toml",
                "[project]\nname=\"example\"\nversion=\"1\"\n",
            ),
            ("pkg/__init__.py", ""),
            ("pkg/orders.py", "def load(x):\n    return x + 1\n"),
            ("README.md", "Use this package to load orders.\n"),
        ] {
            write(root, name, text);
        }
        for &(module, body) in PASSING_RENAME_BOUNDARIES {
            write(
                root,
                &format!("pkg/{module}.py"),
                &format!("from pkg.orders import load\n{body}\n"),
            );
        }
        let planned = plans(root, rule);
        assert_eq!(planned.len(), 1, "passing boundaries");
        let answers = vec![answer(&planned[0], &json!({"new_name": "load_orders"}))];
        let result = apply(root, rule, &json!({"answers": answers}));
        assert!(result.status.success(), "passing boundaries: {result:?}");
        python(
            root,
            &["-c", "import pkg.c_lambda, pkg.c_iter, pkg.c_prose"],
        );
    }

    for &(label, body) in REFUSAL_RENAME_BOUNDARIES {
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
        assert!(!result.status.success(), "{label}: unsafe rename");
        for (name, text) in files {
            assert_eq!(
                fs::read_to_string(root.join(name)).unwrap(),
                text,
                "{label}: partial write to {name}"
            );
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
}
