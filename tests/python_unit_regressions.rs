//! Regression tests for defects fixed in the python rule unit.

use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::{json, Value};
use tempfile::TempDir;

fn run_xpd(dir: &Path, args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_xpd"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run xpd");
    assert!(
        matches!(output.status.code(), Some(0 | 1)),
        "xpd failed ({:?}): {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("parse xpd JSON")
}

#[test]
fn pymoo_deprecated_feasible_plan_uses_uppercase_feas_example() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("example.py"),
        "from pymoo.optimize import minimize\n\ndef f(pop):\n    return pop.get(\"feasible\")\n",
    )
    .unwrap();

    let bundle = run_xpd(
        dir.path(),
        &[
            "plan",
            "example.py",
            "--rule",
            "pymoo/deprecated-in-pymoo",
            "--format",
            "json",
        ],
    );
    let plans = bundle["plans"].as_array().unwrap();
    assert_eq!(plans.len(), 1, "{bundle:#}");
    assert_eq!(plans[0]["evidence"]["example"], "\"FEAS\"");
}

#[test]
fn pymoo_has_terminated_assignment_offers_plan_instead_of_deleting_line() {
    let dir = TempDir::new().unwrap();
    let source = "import pickle\nfrom pymoo.optimize import minimize\n\ndef resume():\n    with open(\"c.pkl\", \"rb\") as f:\n        checkpoint = pickle.load(f)\n    checkpoint.has_terminated = False\n    return minimize(None, checkpoint)\n";
    let file = dir.path().join("example.py");
    fs::write(&file, source).unwrap();

    let report = run_xpd(
        dir.path(),
        &[
            "check",
            "example.py",
            "--rule",
            "pymoo/has-terminated-assignment",
            "--fix",
            "--unsafe-fixes",
            "--format",
            "json",
        ],
    );
    let issues = report["issues"].as_array().unwrap();
    assert_eq!(issues.len(), 1, "{report:#}");
    assert!(issues[0]["fix"].is_null());
    assert_eq!(issues[0]["fix_plan"], "replace-node");
    assert_eq!(fs::read_to_string(&file).unwrap(), source);

    let bundle = run_xpd(
        dir.path(),
        &[
            "plan",
            "example.py",
            "--rule",
            "pymoo/has-terminated-assignment",
            "--format",
            "json",
        ],
    );
    let plans = bundle["plans"].as_array().unwrap();
    assert_eq!(plans.len(), 1, "{bundle:#}");
    assert_eq!(plans[0]["kind"], "replace-node");
    assert!(plans[0]["evidence"]["example"]
        .as_str()
        .unwrap()
        .contains("MaximumGenerationTermination"));
}

#[test]
fn pymoo_removed_joblib_import_keeps_alias_and_siblings_without_lossy_plan() {
    let dir = TempDir::new().unwrap();
    let commented = dir.path().join("commented.py");
    fs::write(
        &commented,
        "from pymoo.core.problem import (\n    Problem,\n    JoblibParallelization as Joblib,  # note\n)\n",
    )
    .unwrap();

    let bundle = run_xpd(
        dir.path(),
        &[
            "plan",
            "commented.py",
            "--rule",
            "pymoo/removed-in-pymoo",
            "--format",
            "json",
        ],
    );
    let plans = bundle["plans"].as_array().unwrap();
    assert_eq!(plans.len(), 1, "{bundle:#}");
    assert_eq!(plans[0]["kind"], "refactor-brief", "{bundle:#}");
    assert!(
        plans[0]["candidates"].as_array().unwrap().is_empty(),
        "{bundle:#}"
    );

    let file = dir.path().join("example.py");
    fs::write(
        &file,
        "from pymoo.core.problem import (\n    Problem,\n    JoblibParallelization as Joblib,\n)\n",
    )
    .unwrap();

    let _ = run_xpd(
        dir.path(),
        &[
            "check",
            "example.py",
            "--rule",
            "pymoo/removed-in-pymoo",
            "--fix",
            "--unsafe-fixes",
            "--format",
            "json",
        ],
    );
    let fixed = fs::read_to_string(&file).unwrap();
    assert!(fixed.contains("Problem"), "{fixed}");
    assert!(
        fixed.contains("from pymoo.parallelization.joblib import JoblibParallelization as Joblib"),
        "{fixed}"
    );
}

#[test]
fn quantile_forest_constructor_plan_targets_default_quantiles_and_clears_diagnostic() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("example.py");
    fs::write(
        &file,
        "from quantile_forest import RandomForestQuantileRegressor\n\nreg = RandomForestQuantileRegressor(default_quantiles=-0.1, random_state=0)\n",
    )
    .unwrap();

    let bundle = run_xpd(
        dir.path(),
        &[
            "plan",
            "example.py",
            "--rule",
            "quantile_forest/quantile-out-of-range",
            "--format",
            "json",
        ],
    );
    let plans = bundle["plans"].as_array().unwrap();
    assert_eq!(plans.len(), 1, "{bundle:#}");
    let plan = &plans[0];
    assert_eq!(plan["kind"], "choose-kwarg-enum");

    let answer = json!({
        "answers": [{
            "plan_id": plan["plan_id"],
            "file_sha256": plan["file_sha256"],
            "params": { "value": "0.5" }
        }]
    });
    let answer_path = dir.path().join("answer.json");
    fs::write(&answer_path, serde_json::to_string(&answer).unwrap()).unwrap();

    let _ = run_xpd(
        dir.path(),
        &[
            "check",
            "example.py",
            "--rule",
            "quantile_forest/quantile-out-of-range",
            "--apply-plan",
            "answer.json",
            "--format",
            "json",
        ],
    );
    let updated = fs::read_to_string(&file).unwrap();
    assert!(updated.contains("default_quantiles=0.5"), "{updated}");
    assert!(!updated.contains(", quantiles="), "{updated}");
    assert!(!updated.contains("-0.1"), "{updated}");

    let recheck = run_xpd(
        dir.path(),
        &[
            "check",
            "example.py",
            "--rule",
            "quantile_forest/quantile-out-of-range",
            "--format",
            "json",
        ],
    );
    assert!(
        recheck["issues"].as_array().unwrap().is_empty(),
        "{recheck:#}"
    );
}

#[test]
fn hasattr_probe_ternary_requires_probed_name_to_match_read_attribute() {
    let dir = TempDir::new().unwrap();
    let mismatch = dir.path().join("mismatch.py");
    let mismatch_src = "def read(o):\n    return o.value if hasattr(o, \"legacy\") else o.other\n";
    fs::write(&mismatch, mismatch_src).unwrap();

    let report = run_xpd(
        dir.path(),
        &[
            "check",
            "mismatch.py",
            "--rule",
            "python/hasattr-probe",
            "--fix",
            "--unsafe-fixes",
            "--format",
            "json",
        ],
    );
    let issues = report["issues"].as_array().unwrap();
    assert_eq!(issues.len(), 1, "{report:#}");
    assert!(issues[0]["fix"].is_null(), "{report:#}");
    assert_eq!(issues[0]["fix_plan"], "replace-node");
    assert!(issues[0]["message"]
        .as_str()
        .unwrap()
        .contains("typing.Protocol"));
    assert_eq!(fs::read_to_string(&mismatch).unwrap(), mismatch_src);

    let matched = dir.path().join("matched.py");
    fs::write(
        &matched,
        "def read(o):\n    return o.tstats if hasattr(o, \"tstats\") else o.tvalues\n",
    )
    .unwrap();
    let matched_report = run_xpd(
        dir.path(),
        &[
            "check",
            "matched.py",
            "--rule",
            "python/hasattr-probe",
            "--format",
            "json",
        ],
    );
    let matched_issues = matched_report["issues"].as_array().unwrap();
    assert_eq!(matched_issues.len(), 1, "{matched_report:#}");
    assert_eq!(matched_issues[0]["fix"], "unsafe");
    let _ = run_xpd(
        dir.path(),
        &[
            "check",
            "matched.py",
            "--rule",
            "python/hasattr-probe",
            "--fix",
            "--unsafe-fixes",
            "--format",
            "json",
        ],
    );
    assert_eq!(
        fs::read_to_string(&matched).unwrap(),
        "def read(o):\n    return o.tstats\n"
    );
}

#[test]
fn symbol_alias_exempts_only_earlier_module_level_value_bindings() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("example.py"),
        "def parse_orders():\n    return 1\n\n\
         legacy = parse_orders\n\
         parse_orders = wrap(parse_orders)\n\n\
         value = 3\n\n\
         class Widget:\n    def value(self):\n        return 1\n\n    other = value\n\n\
         df = load_data()\n\
         result = df\n",
    )
    .unwrap();

    let report = run_xpd(
        dir.path(),
        &[
            "check",
            "example.py",
            "--rule",
            "python/symbol-alias",
            "--format",
            "json",
        ],
    );
    let lines: Vec<u64> = report["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|issue| issue["line"].as_u64().unwrap())
        .collect();
    assert_eq!(lines, vec![4, 13], "{report:#}");
}
