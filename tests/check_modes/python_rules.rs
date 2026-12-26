use super::{Value, advisory, answer, apply, json, only, plans, project, read, report, rows, xpd};

#[test]
fn pymoo_deprecated_feasible_plan_uses_uppercase_feas_example() {
    let dir = project(
        "",
        &[(
            "example.py",
            "from pymoo.optimize import minimize\n\ndef f(pop):\n    return pop.get(\"feasible\")\n",
        )],
    );
    let bundle = plans(dir.path(), "example.py", "pymoo/deprecated-in-pymoo");
    assert_eq!(only(&bundle, "plans")["evidence"]["example"], "\"FEAS\"");
}

#[test]
fn pymoo_has_terminated_assignment_offers_plan_instead_of_deleting_line() {
    let source = "import pickle\nfrom pymoo.optimize import minimize\n\ndef resume():\n    with open(\"c.pkl\", \"rb\") as f:\n        checkpoint = pickle.load(f)\n    checkpoint.has_terminated = False\n    return minimize(None, checkpoint)\n";
    let dir = project("", &[("example.py", source)]);
    let root = dir.path();
    let rule = "pymoo/has-terminated-assignment";

    let data = report(
        xpd(root).args([
            "check",
            "example.py",
            "--rule",
            rule,
            "--fix",
            "--unsafe-fixes",
        ]),
        &[1],
    );
    advisory(only(&data, "issues"), "replace-node");
    assert_eq!(read(root, "example.py"), source);

    let bundle = plans(root, "example.py", rule);
    let plan = only(&bundle, "plans");
    assert_eq!(plan["kind"], "replace-node");
    assert!(
        plan["evidence"]["example"]
            .as_str()
            .unwrap()
            .contains("MaximumGenerationTermination")
    );
}

#[test]
fn pymoo_removed_joblib_import_keeps_alias_and_siblings_without_lossy_plan() {
    let dir = project(
        "",
        &[
            (
                "commented.py",
                "from pymoo.core.problem import (\n    Problem,\n    JoblibParallelization as Joblib,  # note\n)\n",
            ),
            (
                "example.py",
                "from pymoo.core.problem import (\n    Problem,\n    JoblibParallelization as Joblib,\n)\n",
            ),
        ],
    );
    let root = dir.path();
    let rule = "pymoo/removed-in-pymoo";

    let bundle = plans(root, "commented.py", rule);
    let plan = only(&bundle, "plans");
    assert_eq!(plan["kind"], "refactor-brief", "{bundle:#}");
    assert_eq!(plan["candidates"], json!([]), "{bundle:#}");

    let fixed_report = report(
        xpd(root).args([
            "check",
            "example.py",
            "--rule",
            rule,
            "--fix",
            "--unsafe-fixes",
        ]),
        &[0],
    );
    assert!(rows(&fixed_report, "issues").is_empty(), "{fixed_report:#}");
    let fixed = read(root, "example.py");
    assert!(fixed.contains("Problem"), "{fixed}");
    assert!(
        fixed.contains("from pymoo.parallelization.joblib import JoblibParallelization as Joblib"),
        "{fixed}"
    );
}

#[test]
fn quantile_forest_constructor_plan_targets_default_quantiles_and_clears_diagnostic() {
    let dir = project(
        "",
        &[(
            "example.py",
            "from quantile_forest import RandomForestQuantileRegressor\n\nreg = RandomForestQuantileRegressor(default_quantiles=-0.1, random_state=0)\n",
        )],
    );
    let root = dir.path();
    let rule = "quantile_forest/quantile-out-of-range";

    let bundle = plans(root, "example.py", rule);
    let plan = only(&bundle, "plans");
    assert_eq!(plan["kind"], "choose-kwarg-enum");

    let out = apply(
        root,
        "example.py",
        &["--rule", rule],
        &[answer(plan, &json!({ "value": "0.5" }))],
    );
    assert!(out.status.success(), "{out:?}");
    let applied: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(applied["applied"], 1, "{applied}");

    let updated = read(root, "example.py");
    assert!(updated.contains("default_quantiles=0.5"), "{updated}");
    assert!(!updated.contains(", quantiles="), "{updated}");
    assert!(!updated.contains("-0.1"), "{updated}");

    let recheck = report(
        xpd(root).args(["check", "example.py", "--rule", rule]),
        &[0],
    );
    assert!(rows(&recheck, "issues").is_empty(), "{recheck:#}");
}

#[test]
fn hasattr_probe_ternary_requires_probed_name_to_match_read_attribute() {
    let mismatch_src = "def read(o):\n    return o.value if hasattr(o, \"legacy\") else o.other\n";
    let matched_src =
        "def read(o):\n    return o.tstats if hasattr(o, \"tstats\") else o.tvalues\n";
    let dir = project(
        "",
        &[("mismatch.py", mismatch_src), ("matched.py", matched_src)],
    );
    let root = dir.path();
    let rule = "python/hasattr-probe";

    let mismatch_report = report(
        xpd(root).args([
            "check",
            "mismatch.py",
            "--rule",
            rule,
            "--fix",
            "--unsafe-fixes",
        ]),
        &[0],
    );
    let issue = only(&mismatch_report, "issues");
    advisory(issue, "replace-node");
    assert!(
        issue["message"]
            .as_str()
            .unwrap()
            .contains("typing.Protocol")
    );
    assert_eq!(read(root, "mismatch.py"), mismatch_src);

    let matched_report = report(
        xpd(root).args(["check", "matched.py", "--rule", rule]),
        &[0],
    );
    assert_eq!(only(&matched_report, "issues")["fix"], "unsafe");

    let fixed = report(
        xpd(root).args([
            "check",
            "matched.py",
            "--rule",
            rule,
            "--fix",
            "--unsafe-fixes",
        ]),
        &[0],
    );
    assert!(rows(&fixed, "issues").is_empty(), "{fixed:#}");
    assert_eq!(
        read(root, "matched.py"),
        "def read(o):\n    return o.tstats\n"
    );
}

#[test]
fn symbol_alias_exempts_only_earlier_module_level_value_bindings() {
    let dir = project(
        "",
        &[(
            "example.py",
            "def parse_orders():\n    return 1\n\nlegacy = parse_orders\nparse_orders = wrap(parse_orders)\n\nvalue = 3\n\nclass Widget:\n    def value(self):\n        return 1\n\n    other = value\n\ndf = load_data()\nresult = df\n",
        )],
    );
    let data = report(
        xpd(dir.path()).args(["check", "example.py", "--rule", "python/symbol-alias"]),
        &[0],
    );
    let lines: Vec<u64> = rows(&data, "issues")
        .iter()
        .map(|issue| issue["line"].as_u64().unwrap())
        .collect();
    assert_eq!(lines, vec![4, 13], "{data:#}");
}
