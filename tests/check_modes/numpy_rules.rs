use super::{Value, json, plans, project, read, report, rows, xpd};

#[test]
fn fromstring_positional_and_named_separators() {
    let dir = project(
        "",
        &[(
            "parse.py",
            r#"import numpy as np

def binary_calls(buf, arr):
    a1 = np.fromstring(buf)
    a2 = np.fromstring(buf, dtype=np.float64)
    a3 = np.fromstring(buf, np.uint8, -1)
    a4 = np.fromstring(buf, np.uint8, -1, like=arr)
    a5 = np.fromstring(buf, dtype=np.uint8, sep="")
    a6 = np.fromstring(buf, np.uint8, -1, sep='')
    a7 = np.fromstring(buf, np.uint8, -1, "")
    a8 = np.fromstring(buf, np.uint8, -1, '')
    a9 = np.fromstring(b"", np.uint8, -1, "")
    a10 = np.fromstring(buf, np.uint8, -1, "", like=arr)
    a11 = np.fromstring(buf, dtype=np.uint8, count=-1, like=arr)
    return a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11

def text_calls(delim, args, kw, arr):
    b1 = np.fromstring("1 2", sep=" ")
    b2 = np.fromstring("1 2", float, -1, sep=" ")
    b3 = np.fromstring("1 2", sep=delim)
    b4 = np.fromstring("1 2", float, -1, " ")
    b5 = np.fromstring("1,2", float, 2, ",")
    b6 = np.fromstring("1 2", float, -1, delim)
    b7 = np.fromstring("1 2", float, -1, " ", like=arr)
    b8 = np.fromstring("1 2", *args)
    b9 = np.fromstring("1 2", **kw)
    b10 = np.fromstring(
        "1 2",  # data
        float,
        -1,
        " ",
    )
    return b1, b2, b3, b4, b5, b6, b7, b8, b9, b10
"#,
        )],
    );
    let root = dir.path();
    let rule = "numpy/removed-in-numpy-2";

    let data = report(xpd(root).args(["check", "parse.py", "--rule", rule]), &[1]);
    let lines: Vec<u64> = rows(&data, "issues")
        .iter()
        .map(|issue| issue["line"].as_u64().unwrap())
        .collect();
    assert_eq!(lines, (4..=14).collect::<Vec<_>>());

    let fixed_report = report(
        xpd(root).args([
            "check",
            "parse.py",
            "--rule",
            rule,
            "--fix",
            "--unsafe-fixes",
        ]),
        &[0],
    );
    assert!(rows(&fixed_report, "issues").is_empty(), "{fixed_report}");
    let fixed = read(root, "parse.py");
    for expected in [
        "a5 = np.frombuffer(buf, dtype=np.uint8)",
        "a6 = np.frombuffer(buf, np.uint8, -1)",
        "a7 = np.frombuffer(buf, np.uint8, -1)",
        "a8 = np.frombuffer(buf, np.uint8, -1)",
        "a9 = np.frombuffer(b\"\", np.uint8, -1)",
        "a10 = np.frombuffer(buf, np.uint8, -1, like=arr)",
        "b4 = np.fromstring(\"1 2\", float, -1, \" \")",
        "b1 = np.fromstring(\"1 2\", sep=\" \")",
    ] {
        assert!(fixed.contains(expected), "missing `{expected}`:\n{fixed}");
    }

    let recheck = report(xpd(root).args(["check", "parse.py", "--rule", rule]), &[0]);
    assert!(
        rows(&recheck, "issues").is_empty(),
        "fromstring fix must clear all diagnostics: {recheck}"
    );
}

#[test]
fn numpy_fix_plan_examples_defaults_and_briefs() {
    let dir = project(
        "",
        &[(
            "plans.py",
            r#"import numpy as np

def plans(a, b, shape, values, labels, unique_labels, count, f):
    np.testing.assert_approx_equal(a, b, significant=4)
    np.testing.assert_warns(DeprecationWarning, f)
    with np.testing.suppress_warnings():
        pass
    np.fft.fftn(a, s=tuple(shape))
    a.tofile("raw.bin", sep=",")
    z = np.fromfile("raw.bin", sep=",")
    rows = np.array([np.where(labels == k, values, 0.0) for k in unique_labels])
    out = {}
    for k in range(count):
        out[k] = np.median(values[labels == k], axis=0)
    return z, rows, out
"#,
        )],
    );
    let data = plans(dir.path(), "plans.py", "numpy");
    let plan_list = rows(&data, "plans");
    let find_plan = |rule: &str, line: u64| -> &Value {
        plan_list
            .iter()
            .find(|plan| plan["rule"] == rule && plan["line"] == line)
            .unwrap_or_else(|| panic!("missing plan for {rule} at line {line}: {plan_list:#?}"))
    };

    for (rule, line, expected) in [
        (
            "numpy/almost-equal-assert",
            4,
            "np.testing.assert_allclose(actual, desired, rtol=1e-6)",
        ),
        ("numpy/deprecated-in-numpy-2", 5, "warnings.catch_warnings"),
        ("numpy/deprecated-in-numpy-2", 6, "warnings.catch_warnings"),
    ] {
        assert_eq!(find_plan(rule, line)["evidence"]["example"], expected);
    }

    let fftn = find_plan("numpy/deprecated-in-numpy-2", 8);
    assert!(
        fftn["holes"][0].get("default").is_none_or(Value::is_null),
        "fftn plan must not suggest a hardcoded 2-axis default: {fftn}"
    );
    assert_eq!(
        fftn["candidates"],
        json!([]),
        "fftn plan must not offer (-2, -1) candidate: {fftn}"
    );

    for (rule, line, must_contain, must_not_contain) in [
        ("numpy/file-roundtrip", 10, "tofile/fromfile", "savetxt"),
        ("numpy/mask-per-label", 11, "broadcast", "bincount"),
        ("numpy/mask-per-label", 13, "groupby", "bincount"),
    ] {
        let contract = find_plan(rule, line)["evidence"]["contract"]
            .as_str()
            .unwrap();
        assert!(
            contract.contains(must_contain) && !contract.contains(must_not_contain),
            "{rule}:{line}: {contract}"
        );
    }
}

#[test]
fn recursive_inexact_step_and_folded_poly_rules() {
    let dir = project(
        "",
        &[(
            "refactor_edges.py",
            "import numpy as np\n\ndef check(c, a, b):\n    g1 = np.arange(0, 1, -0.1)\n    g2 = np.arange(0, 1, --0.1)\n    g3 = np.arange(0, 1, -0.5)\n    p1 = np.polyder(c)\n    p2 = np.polyint(a + b)\n    return g1, g2, g3, p1, p2\n",
        )],
    );
    let root = dir.path();

    let data = report(
        xpd(root).args([
            "check",
            "refactor_edges.py",
            "--rule",
            "numpy/arange-float-step",
            "--rule",
            "numpy/legacy-polynomial",
        ]),
        &[0],
    );
    let found: Vec<(u64, &str)> = rows(&data, "issues")
        .iter()
        .map(|issue| {
            (
                issue["line"].as_u64().unwrap(),
                issue["rule"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        found,
        vec![
            (4, "arange-float-step"),
            (5, "arange-float-step"),
            (7, "legacy-polynomial"),
            (8, "legacy-polynomial"),
        ]
    );

    let fixed_report = report(
        xpd(root).args([
            "check",
            "refactor_edges.py",
            "--rule",
            "numpy/legacy-polynomial",
            "--fix",
            "--unsafe-fixes",
        ]),
        &[0],
    );
    assert!(rows(&fixed_report, "issues").is_empty(), "{fixed_report}");
    let fixed = read(root, "refactor_edges.py");
    assert!(
        fixed.contains("p1 = np.polynomial.polynomial.polyder(c[::-1])[::-1]"),
        "{fixed}"
    );
    assert!(
        fixed.contains("p2 = np.polynomial.polynomial.polyint((a + b)[::-1])[::-1]"),
        "{fixed}"
    );
}

#[test]
fn numpy_migration_keeps_a_seed_used_by_sklearn() {
    let source = "import numpy as np
from sklearn.ensemble import RandomForestClassifier
np.random.seed(42)
x = np.random.rand(4)
model = RandomForestClassifier()
";
    let dir = project("", &[("seed.py", source)]);
    let rule = "numpy/legacy-random";
    let result = super::check(
        dir.path(),
        &["seed.py", "--rule", rule, "--fix", "--unsafe-fixes"],
    );
    assert_eq!(result["fixed"], 0);
    assert_eq!(read(dir.path(), "seed.py"), source);
    let report = plans(dir.path(), "seed.py", rule);
    let items = rows(&report, "plans");
    assert!(!items.is_empty());
    assert!(items.iter().all(|plan| plan["kind"] == "refactor-brief"));
}
