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
