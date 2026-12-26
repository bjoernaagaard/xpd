//! Behavioral regression tests for NumPy pack rules, fixes, and fix plans.
use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;
use tempfile::tempdir;

fn run_xpd(args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_xpd"))
        .args(args)
        .output()
        .expect("xpd binary runs");
    assert!(
        matches!(output.status.code(), Some(0 | 1)),
        "unexpected exit {:?}: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("xpd emits JSON")
}

fn write_case(dir: &Path, name: &str, source: &str) -> std::path::PathBuf {
    let path = dir.join(name);
    fs::write(&path, source).expect("write test Python file");
    path
}

#[test]
fn fromstring_positional_and_named_separators() {
    let dir = tempdir().expect("tempdir");
    let source = "\
import numpy as np

def binary_calls(buf, arr):
    a1 = np.fromstring(buf)
    a2 = np.fromstring(buf, dtype=np.float64)
    a3 = np.fromstring(buf, np.uint8, -1)
    a4 = np.fromstring(buf, np.uint8, -1, like=arr)
    a5 = np.fromstring(buf, dtype=np.uint8, sep=\"\")
    a6 = np.fromstring(buf, np.uint8, -1, sep='')
    a7 = np.fromstring(buf, np.uint8, -1, \"\")
    a8 = np.fromstring(buf, np.uint8, -1, '')
    a9 = np.fromstring(b\"\", np.uint8, -1, \"\")
    a10 = np.fromstring(buf, np.uint8, -1, \"\", like=arr)
    a11 = np.fromstring(buf, dtype=np.uint8, count=-1, like=arr)
    return a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11

def text_calls(delim, args, kw, arr):
    b1 = np.fromstring(\"1 2\", sep=\" \")
    b2 = np.fromstring(\"1 2\", float, -1, sep=\" \")
    b3 = np.fromstring(\"1 2\", sep=delim)
    b4 = np.fromstring(\"1 2\", float, -1, \" \")
    b5 = np.fromstring(\"1,2\", float, 2, \",\")
    b6 = np.fromstring(\"1 2\", float, -1, delim)
    b7 = np.fromstring(\"1 2\", float, -1, \" \", like=arr)
    b8 = np.fromstring(\"1 2\", *args)
    b9 = np.fromstring(\"1 2\", **kw)
    b10 = np.fromstring(
        \"1 2\",  # data
        float,
        -1,
        \" \",
    )
    return b1, b2, b3, b4, b5, b6, b7, b8, b9, b10
";
    let path = write_case(dir.path(), "parse.py", source);
    let path_str = path.to_str().expect("utf8 path");

    let report = run_xpd(&[
        "check",
        path_str,
        "--rule",
        "numpy/removed-in-numpy-2",
        "--format",
        "json",
    ]);
    let lines: Vec<u64> = report["issues"]
        .as_array()
        .expect("issues array")
        .iter()
        .map(|issue| issue["line"].as_u64().expect("line number"))
        .collect();
    assert_eq!(lines, (4..=14).collect::<Vec<_>>());

    run_xpd(&[
        "check",
        path_str,
        "--rule",
        "numpy/removed-in-numpy-2",
        "--fix",
        "--unsafe-fixes",
        "--format",
        "json",
    ]);
    let fixed = fs::read_to_string(&path).expect("read fixed file");
    assert!(fixed.contains("a5 = np.frombuffer(buf, dtype=np.uint8)"));
    assert!(fixed.contains("a6 = np.frombuffer(buf, np.uint8, -1)"));
    assert!(fixed.contains("a7 = np.frombuffer(buf, np.uint8, -1)"));
    assert!(fixed.contains("a8 = np.frombuffer(buf, np.uint8, -1)"));
    assert!(fixed.contains("a9 = np.frombuffer(b\"\", np.uint8, -1)"));
    assert!(fixed.contains("a10 = np.frombuffer(buf, np.uint8, -1, like=arr)"));
    assert!(fixed.contains("b4 = np.fromstring(\"1 2\", float, -1, \" \")"));
    assert!(fixed.contains("b1 = np.fromstring(\"1 2\", sep=\" \")"));

    let recheck = run_xpd(&[
        "check",
        path_str,
        "--rule",
        "numpy/removed-in-numpy-2",
        "--format",
        "json",
    ]);
    assert!(
        recheck["issues"]
            .as_array()
            .expect("issues array")
            .is_empty(),
        "fromstring fix must clear all diagnostics: {recheck}"
    );
}

#[test]
fn numpy_fix_plan_examples_defaults_and_briefs() {
    let dir = tempdir().expect("tempdir");
    let source = "\
import numpy as np

def plans(a, b, shape, values, labels, unique_labels, count, f):
    np.testing.assert_approx_equal(a, b, significant=4)
    np.testing.assert_warns(DeprecationWarning, f)
    with np.testing.suppress_warnings():
        pass
    np.fft.fftn(a, s=tuple(shape))
    a.tofile(\"raw.bin\", sep=\",\")
    z = np.fromfile(\"raw.bin\", sep=\",\")
    rows = np.array([np.where(labels == k, values, 0.0) for k in unique_labels])
    out = {}
    for k in range(count):
        out[k] = np.median(values[labels == k], axis=0)
    return z, rows, out
";
    let path = write_case(dir.path(), "plans.py", source);
    let path_str = path.to_str().expect("utf8 path");

    let report = run_xpd(&[
        "check", path_str, "--rule", "numpy", "--plan", "--format", "json",
    ]);
    let plans = report["plans"].as_array().expect("plans array");
    let find_plan = |rule: &str, line: u64| -> &Value {
        plans
            .iter()
            .find(|plan| plan["rule"] == rule && plan["line"] == line)
            .unwrap_or_else(|| panic!("missing plan for {rule} at line {line}: {plans:#?}"))
    };

    let approx = find_plan("numpy/almost-equal-assert", 4);
    assert_eq!(
        approx["evidence"]["example"],
        "np.testing.assert_allclose(actual, desired, rtol=1e-6)"
    );

    let warns = find_plan("numpy/deprecated-in-numpy-2", 5);
    assert_eq!(warns["evidence"]["example"], "warnings.catch_warnings");

    let suppress = find_plan("numpy/deprecated-in-numpy-2", 6);
    assert_eq!(suppress["evidence"]["example"], "warnings.catch_warnings");

    let fftn = find_plan("numpy/deprecated-in-numpy-2", 8);
    assert!(
        fftn["holes"][0].get("default").is_none() || fftn["holes"][0]["default"].is_null(),
        "fftn plan must not suggest a hardcoded 2-axis default: {fftn}"
    );
    assert!(
        fftn["candidates"]
            .as_array()
            .expect("candidates")
            .is_empty(),
        "fftn plan must not offer (-2, -1) candidate: {fftn}"
    );

    let roundtrip = find_plan("numpy/file-roundtrip", 10);
    let rt_contract = roundtrip["evidence"]["contract"]
        .as_str()
        .expect("contract text");
    assert!(rt_contract.contains("tofile/fromfile"), "{rt_contract}");
    assert!(!rt_contract.contains("savetxt"), "{rt_contract}");

    let comp = find_plan("numpy/mask-per-label", 11);
    let comp_contract = comp["evidence"]["contract"]
        .as_str()
        .expect("contract text");
    assert!(comp_contract.contains("broadcast"), "{comp_contract}");
    assert!(!comp_contract.contains("bincount"), "{comp_contract}");

    let loop_plan = find_plan("numpy/mask-per-label", 13);
    let loop_contract = loop_plan["evidence"]["contract"]
        .as_str()
        .expect("contract text");
    assert!(loop_contract.contains("groupby"), "{loop_contract}");
    assert!(!loop_contract.contains("bincount"), "{loop_contract}");
}

#[test]
fn recursive_inexact_step_and_folded_poly_rules() {
    let dir = tempdir().expect("tempdir");
    let source = "\
import numpy as np

def check(c, a, b):
    g1 = np.arange(0, 1, -0.1)
    g2 = np.arange(0, 1, --0.1)
    g3 = np.arange(0, 1, -0.5)
    p1 = np.polyder(c)
    p2 = np.polyint(a + b)
    return g1, g2, g3, p1, p2
";
    let path = write_case(dir.path(), "refactor_edges.py", source);
    let path_str = path.to_str().expect("utf8 path");

    let report = run_xpd(&[
        "check",
        path_str,
        "--rule",
        "numpy/arange-float-step",
        "--rule",
        "numpy/legacy-polynomial",
        "--format",
        "json",
    ]);
    let found: Vec<(u64, &str)> = report["issues"]
        .as_array()
        .expect("issues")
        .iter()
        .map(|issue| {
            (
                issue["line"].as_u64().expect("line"),
                issue["rule"].as_str().expect("rule"),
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

    run_xpd(&[
        "check",
        path_str,
        "--rule",
        "numpy/legacy-polynomial",
        "--fix",
        "--unsafe-fixes",
        "--format",
        "json",
    ]);
    let fixed = fs::read_to_string(&path).expect("read fixed file");
    assert!(fixed.contains("p1 = np.polynomial.polynomial.polyder(c[::-1])[::-1]"));
    assert!(fixed.contains("p2 = np.polynomial.polynomial.polyint((a + b)[::-1])[::-1]"));
}
