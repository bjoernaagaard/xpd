//! Hoisting fixes name the new local after the expression it holds (SPEC X10).
//! `repeated-call`, `repeated-mask` and `loop-invariant-call` used to emit
//! `cached_val`, `mask_val` and `invariant_val`, names that say nothing about the value.

use super::{TempDir, read, write, xpd};
use std::collections::BTreeMap;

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
    let dir = TempDir::new().expect("create temp workspace");
    let root = dir.path();
    let mut by_rule: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (idx, &(_, rule, source, _)) in ROWS.iter().enumerate() {
        let name = format!("case_{idx}.py");
        write(root, &name, source);
        by_rule.entry(rule).or_default().push(name);
    }
    let mut stdouts: BTreeMap<&str, String> = BTreeMap::new();
    for (rule, files) in by_rule {
        let out = xpd(root)
            .env_remove("VIRTUAL_ENV")
            .args(["check", "--rule", rule, "--fix", "--unsafe-fixes"])
            .args(&files)
            .output()
            .expect("run xpd");
        stdouts.insert(rule, String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let mut failures = Vec::new();
    for (idx, &(row, rule, _, expected)) in ROWS.iter().enumerate() {
        let fixed = read(root, &format!("case_{idx}.py"));
        let generic = ["cached_val", "mask_val", "invariant_val"]
            .iter()
            .any(|name| fixed.contains(name));
        if generic || !fixed.contains(expected) {
            failures.push(format!(
                "{row}: expected `{expected}`\n--- fixed source ---\n{fixed}--- xpd stdout ---\n{}",
                stdouts[rule]
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Comprehension and call-argument rewrites name what they bind after what it holds, or decline
/// (#83): no `collected`, `item_key`, `call_target`, `argument_1` or renamed loop variable such
/// as `host_2`, and no module-level loop. `None` expects the source unchanged.
const COMPREHENSION_ROWS: &[(&str, &str, &str, Option<&str>)] = &[
    (
        "assignment target collects the items",
        "python/comprehension-multi-line",
        "def names(hosts):\n    stripped = [\n        host.strip()\n        for host in hosts\n    ]\n    return stripped\n",
        Some("    stripped = []\n    for host in hosts:\n        stripped.append(host.strip())\n"),
    ),
    (
        "dict comprehension names its value by its key",
        "python/comprehension-multi-line",
        "def tally(runs):\n    return {\n        run[\"name\"]: run[\"count\"]\n        for run in runs\n    }\n",
        Some(
            "    count_by_name = {}\n    for run in runs:\n        count_by_name[run[\"name\"]] = run[\"count\"]\n    return count_by_name\n",
        ),
    ),
    (
        "argument takes the plural of its item",
        "python/comprehension-among-arguments",
        "def show(runs, sep):\n    print([run[\"name\"] for run in runs], sep=sep)\n",
        Some("    names = [run[\"name\"] for run in runs]\n    print(names, sep=sep)\n"),
    ),
    (
        "keyword argument takes the keyword",
        "python/comprehension-among-arguments",
        "def show(render, title, runs):\n    shown = render(title, labels=[run[\"name\"] for run in runs])\n    return shown\n",
        Some("    labels = [run[\"name\"] for run in runs]\n"),
    ),
    (
        "one-item for clause binds its names",
        "python/comprehension-two-fors",
        "def parse_env(text):\n    env = {\n        k: v\n        for line in text.splitlines()\n        for k, v in [line.split(\"=\", 1)]\n    }\n    return env\n",
        Some(
            "    env = {}\n    for line in text.splitlines():\n        k, v = line.split(\"=\", 1)\n        env[k] = v\n",
        ),
    ),
    (
        "multi-line call argument takes its callee",
        "python/multi-line-call-argument",
        "def labels(text):\n    found = []\n    found.append(\n        \"{name}:{price}\".format(\n            name=text,\n            price=text,\n        )\n    )\n    return found\n",
        Some("    format_result = \"{name}:{price}\".format(\n"),
    ),
    (
        "method of a parameter declines rather than bind call_target",
        "python/comprehension-multi-line",
        "def audit(hosts, findings):\n    findings.append([\n        host.upper()\n        for host in hosts\n    ])\n",
        None,
    ),
    (
        "loop variable used elsewhere declines rather than rename it",
        "python/comprehension-multi-line",
        "def tally(runs):\n    for run in runs:\n        print(run)\n    return {\n        run[\"name\"]: run[\"count\"]\n        for run in runs\n    }\n",
        None,
    ),
    (
        "item with no name declines",
        "python/comprehension-multi-line",
        "def report(runs):\n    return \"\\n\".join(\n        f\"{run}\"\n        for run in runs\n    )\n",
        None,
    ),
    (
        "comprehension in a module-level dict stays",
        "python/comprehension-multi-line",
        "TIER_FILES = {\n    \"cramped.html\": \"\".join(\n        f\"<tr>{i}</tr>\"\n        for i in range(6)\n    ),\n}\n",
        None,
    ),
    (
        "module-level list comprehension stays",
        "python/comprehension-multi-line",
        "RAW = [\" a \"]\nTRIMMED = [\n    raw.strip()\n    for raw in RAW\n]\n",
        None,
    ),
];

#[test]
fn comprehension_fix_names_boundary_table() {
    let placeholder = |fixed: &str| {
        ["collected", "item_key", "call_target", "argument_", "_2"]
            .into_iter()
            .find(|name| fixed.contains(name))
    };
    let dir = TempDir::new().expect("create temp workspace");
    let root = dir.path();
    let mut by_rule: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (idx, &(_, rule, source, _)) in COMPREHENSION_ROWS.iter().enumerate() {
        let name = format!("case_{idx}.py");
        write(root, &name, source);
        by_rule.entry(rule).or_default().push(name);
    }
    let mut stdouts: BTreeMap<&str, String> = BTreeMap::new();
    for (rule, files) in by_rule {
        let out = xpd(root)
            .env_remove("VIRTUAL_ENV")
            .args(["check", "--rule", rule, "--fix", "--unsafe-fixes"])
            .args(&files)
            .output()
            .expect("run xpd");
        stdouts.insert(rule, String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let mut failures = Vec::new();
    for (idx, &(row, rule, source, expected)) in COMPREHENSION_ROWS.iter().enumerate() {
        let fixed = read(root, &format!("case_{idx}.py"));
        let wrong = match expected {
            Some(expected) => !fixed.contains(expected),
            None => fixed != source,
        };
        if wrong || placeholder(&fixed).is_some() {
            failures.push(format!(
                "{row}: expected {expected:?}\n--- fixed source ---\n{fixed}--- xpd stdout ---\n{}",
                stdouts[rule]
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
