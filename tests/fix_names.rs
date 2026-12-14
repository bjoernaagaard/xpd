//! Hoisting fixes name the new local after the expression it holds (SPEC X10).
//! `repeated-call`, `repeated-mask` and `loop-invariant-call` used to emit
//! `cached_val`, `mask_val` and `invariant_val`, names that say nothing about the value.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use tempfile::TempDir;

fn xpd(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xpd"))
        .current_dir(root)
        .env("XPD_NO_CACHE", "1")
        .env_remove("VIRTUAL_ENV")
        .args(args)
        .output()
        .expect("run xpd")
}

/// (row, rule, source, expected hoisted assignment)
const ROWS: &[(&str, &str, &str, &str)] = &[
    (
        "plain call takes its callee",
        "optimize/repeated-call",
        "def page_range(pages):\n    return \",\".join(str(page) for page in pages)\n\n\ndef run(pages):\n    command = [\"--page-range\", page_range(pages)]\n    note = f\"pages {page_range(pages)}\"\n    return command, note\n",
        "page_range_result = page_range(pages)",
    ),
    (
        "builtin call takes its callee",
        "optimize/repeated-call",
        "def counts(results):\n    read = sum(results)\n    failed = len(results) - sum(results)\n    return read, failed\n",
        "sum_result = sum(results)",
    ),
    (
        "getter drops its get_ prefix",
        "optimize/repeated-call",
        "def get_config(path):\n    return path.upper()\n\n\ndef run(path):\n    first = get_config(path)\n    second = get_config(path)\n    return first, second\n",
        "config = get_config(path)",
    ),
    (
        "attribute call takes the attribute name",
        "optimize/repeated-call",
        "import numpy as np\n\n\ndef norm(x):\n    first = np.sqrt(x)\n    second = np.sqrt(x)\n    return first + second\n",
        "sqrt_result = np.sqrt(x)",
    ),
    (
        "name already taken gets a numeric suffix",
        "optimize/repeated-call",
        "def page_range(pages):\n    return \",\".join(str(page) for page in pages)\n\n\ndef run(pages, page_range_result):\n    first = page_range(pages)\n    second = page_range(pages)\n    return first, second, page_range_result\n",
        "page_range_result_1 = page_range(pages)",
    ),
    (
        "filtered rows take the frame and the column key",
        "optimize/repeated-mask",
        "def split(frame):\n    low = frame[frame[\"a\"] > 1][\"b\"].sum()\n    high = frame[frame[\"a\"] > 1][\"c\"].sum()\n    return low + high\n",
        "frame_where_a = frame[frame[\"a\"] > 1]",
    ),
    (
        "comparison mask takes its compared name",
        "optimize/repeated-mask",
        "def split(values, low_side, high_side, limit):\n    low = low_side[values > limit].sum()\n    high = high_side[values > limit].sum()\n    return low + high\n",
        "values_mask = values > limit",
    ),
    (
        "loop-invariant call takes its callee",
        "optimize/loop-invariant-call",
        "def scale(base):\n    return base * 2\n\n\ndef loop_work(rows, base):\n    seen = []\n    for row in rows:\n        factor = scale(base)\n        seen.append(row * factor)\n    return seen\n",
        "scale_result = scale(base)",
    ),
];

#[test]
fn hoisting_fix_names_boundary_table() {
    let mut failures = Vec::new();
    for (row, rule, source, expected) in ROWS {
        let dir = TempDir::new().expect("create temp workspace");
        let root = dir.path();
        fs::write(root.join("sample.py"), source).expect("write sample.py");
        let out = xpd(
            root,
            &[
                "check",
                "sample.py",
                "--rule",
                rule,
                "--fix",
                "--unsafe-fixes",
            ],
        );
        let fixed = fs::read_to_string(root.join("sample.py")).expect("read sample.py");
        let generic = ["cached_val", "mask_val", "invariant_val"]
            .iter()
            .any(|name| fixed.contains(name));
        if generic || !fixed.contains(expected) {
            failures.push(format!(
                "{row}: expected `{expected}`\n--- fixed source ---\n{fixed}--- xpd stdout ---\n{}",
                String::from_utf8_lossy(&out.stdout)
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
