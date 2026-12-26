//! Behavioral regression tests for specialist pack defects in `shap`, `sklego`, `skfolio`, and `statsmodels`.

use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::{json, Value};
use tempfile::tempdir;

fn run_xpd(cwd: &Path, args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_xpd"))
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("xpd command runs");
    assert!(
        output.status.success() || !output.stdout.is_empty(),
        "xpd {args:?} failed with status {:?}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "xpd {args:?} stdout was not JSON ({error}): {}",
            String::from_utf8_lossy(&output.stdout)
        )
    })
}

#[test]
fn shap_linear_explainer_perturbation_selects_matching_masker() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("explainers.py");
    let source = concat!(
        "import shap\n",
        "\n",
        "def make(model, X, mode):\n",
        "    a = shap.LinearExplainer(model, X, feature_perturbation=\"correlation_dependent\")\n",
        "    b = shap.LinearExplainer(model, masker=X, feature_perturbation=\"correlation_dependent\")\n",
        "    c = shap.LinearExplainer(model, X, feature_perturbation=\"interventional\")\n",
        "    d = shap.LinearExplainer(model, masker=X, feature_perturbation=\"interventional\")\n",
        "    e = shap.LinearExplainer(model, shap.maskers.Impute(X), feature_perturbation=\"correlation_dependent\")\n",
        "    f = shap.LinearExplainer(model, X, feature_perturbation=mode)\n",
        "    return a, b, c, d, e, f\n",
    );
    fs::write(&file, source).expect("write python fixture");

    let fix_report = run_xpd(
        dir.path(),
        &[
            "check",
            "--fix",
            "--unsafe-fixes",
            "--rule",
            "shap/linear-explainer-deprecated-perturbation",
            "--format",
            "json",
            "explainers.py",
        ],
    );
    assert_eq!(fix_report["fixed"], 5);
    assert_eq!(fix_report["issues"].as_array().map(Vec::len), Some(1));

    let rewritten = fs::read_to_string(&file).expect("read rewritten fixture");
    assert!(
        rewritten.contains("a = shap.LinearExplainer(model, shap.maskers.Impute(X))"),
        "positional correlation_dependent must use Impute:\n{rewritten}"
    );
    assert!(
        rewritten.contains("b = shap.LinearExplainer(model, masker=shap.maskers.Impute(X))"),
        "masker= correlation_dependent must use Impute:\n{rewritten}"
    );
    assert!(
        rewritten.contains("c = shap.LinearExplainer(model, shap.maskers.Independent(X))"),
        "positional interventional must use Independent:\n{rewritten}"
    );
    assert!(
        rewritten.contains("d = shap.LinearExplainer(model, masker=shap.maskers.Independent(X))"),
        "masker= interventional must use Independent:\n{rewritten}"
    );
    assert!(
        rewritten.contains("e = shap.LinearExplainer(model, shap.maskers.Impute(X))"),
        "explicit masker must be kept while dropping feature_perturbation:\n{rewritten}"
    );
    assert!(
        rewritten.contains("f = shap.LinearExplainer(model, X, feature_perturbation=mode)"),
        "dynamic feature_perturbation must not be guessed automatically:\n{rewritten}"
    );

    let plans = run_xpd(
        dir.path(),
        &[
            "check",
            "--plan",
            "--rule",
            "shap/linear-explainer-deprecated-perturbation",
            "explainers.py",
        ],
    );
    let plan_list = plans["plans"].as_array().expect("plans array");
    assert_eq!(plan_list.len(), 1);
    assert_eq!(plan_list[0]["kind"], "replace-node");
    assert_eq!(plan_list[0]["candidates"], json!([]));
}

#[test]
fn sklego_decay_estimator_plan_omits_bogus_decay_default() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("decay.py");
    let source = concat!(
        "from sklearn.linear_model import Ridge\n",
        "from sklego.meta import DecayEstimator\n",
        "\n",
        "exp_model = DecayEstimator(Ridge(), decay=0.9, decay_func=\"exponential\")\n",
        "lin_model = DecayEstimator(Ridge(), decay=0.9, decay_func=\"linear\")\n",
    );
    fs::write(&file, source).expect("write python fixture");

    let plans = run_xpd(
        dir.path(),
        &[
            "check",
            "--plan",
            "--rule",
            "sklego/removed-in-sklego",
            "decay.py",
        ],
    );
    let plan_list = plans["plans"].as_array().expect("plans array");
    assert_eq!(plan_list.len(), 2);
    for plan in plan_list {
        assert_eq!(plan["kind"], "replace-node");
        assert_eq!(plan["candidates"], json!([]));
        assert!(plan["holes"][0].get("default").is_none());
        let example = plan["evidence"]["example"]
            .as_str()
            .expect("plan example string");
        assert!(
            example.contains("decay_rate") && !example.contains("\"decay\""),
            "unexpected plan example: {example}"
        );
    }

    let linear_plan = &plan_list[1];
    let answer_file = dir.path().join("answer.json");
    let answer = json!({
        "answers": [{
            "plan_id": linear_plan["plan_id"],
            "file_sha256": linear_plan["file_sha256"],
            "params": {
                "replacement": "DecayEstimator(Ridge(), decay_func=\"linear\", decay_kwargs={\"min_value\": 0.1, \"max_value\": 1.0})"
            }
        }]
    });
    fs::write(
        &answer_file,
        serde_json::to_string_pretty(&answer).expect("serialize answer"),
    )
    .expect("write answer file");

    let applied = run_xpd(
        dir.path(),
        &[
            "check",
            "--apply-plan",
            "answer.json",
            "--rule",
            "sklego/removed-in-sklego",
            "decay.py",
        ],
    );
    assert_eq!(applied["applied"], 1);

    let recheck = run_xpd(
        dir.path(),
        &[
            "check",
            "--rule",
            "sklego/removed-in-sklego",
            "--format",
            "json",
            "decay.py",
        ],
    );
    assert_eq!(recheck["issues"].as_array().map(Vec::len), Some(1));
}

#[test]
fn skfolio_panel_inactive_policy_excludes_zero_for_field_categorical() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("panel.py");
    let source = concat!(
        "from skfolio.containers import Field2D, FieldCategorical, InactivePolicy\n",
        "\n",
        "cat = FieldCategorical(values=[[0, -1]], levels=[\"a\"], inactive_policy=\"zero\")\n",
        "num = Field2D(values=[[0.1, 0.0]], inactive_policy=\"bad\")\n",
    );
    fs::write(&file, source).expect("write python fixture");

    let plans = run_xpd(
        dir.path(),
        &[
            "check",
            "--plan",
            "--rule",
            "skfolio/skfolio-panel-inactive-policy",
            "panel.py",
        ],
    );
    let plan_list = plans["plans"].as_array().expect("plans array");
    assert_eq!(plan_list.len(), 2);

    let cat_plan = plan_list
        .iter()
        .find(|p| p["line"] == 3)
        .expect("FieldCategorical plan");
    assert_eq!(cat_plan["kind"], "choose-kwarg-enum");
    assert_eq!(
        cat_plan["holes"][0]["choices"],
        json!(["InactivePolicy.MISSING", "InactivePolicy.IGNORE"])
    );
    assert_eq!(
        cat_plan["candidates"],
        json!([
            { "value": "InactivePolicy.MISSING" },
            { "value": "InactivePolicy.IGNORE" }
        ])
    );

    let num_plan = plan_list
        .iter()
        .find(|p| p["line"] == 4)
        .expect("Field2D plan");
    assert_eq!(num_plan["kind"], "choose-kwarg-enum");
    assert_eq!(
        num_plan["holes"][0]["choices"],
        json!([
            "InactivePolicy.MISSING",
            "InactivePolicy.IGNORE",
            "InactivePolicy.ZERO"
        ])
    );

    let answer_file = dir.path().join("answer.json");
    let answer = json!({
        "answers": [{
            "plan_id": cat_plan["plan_id"],
            "file_sha256": cat_plan["file_sha256"],
            "params": {
                "value": "InactivePolicy.MISSING"
            }
        }]
    });
    fs::write(
        &answer_file,
        serde_json::to_string_pretty(&answer).expect("serialize answer"),
    )
    .expect("write answer file");

    let applied = run_xpd(
        dir.path(),
        &[
            "check",
            "--apply-plan",
            "answer.json",
            "--rule",
            "skfolio/skfolio-panel-inactive-policy",
            "panel.py",
        ],
    );
    assert_eq!(applied["applied"], 1);

    let recheck = run_xpd(
        dir.path(),
        &[
            "check",
            "--rule",
            "skfolio/skfolio-panel-inactive-policy",
            "--format",
            "json",
            "panel.py",
        ],
    );
    let remaining = recheck["issues"].as_array().expect("issues array");
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0]["line"], 4);
}

#[test]
fn statsmodels_glm_logged_exposure_respects_shadowed_aliases() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("shadowed.py");
    let source = concat!(
        "from math import log as natural_log\n",
        "import numpy as np\n",
        "import statsmodels.api as sm\n",
        "\n",
        "def shadowed_mod(np, y, X, exposure):\n",
        "    sm.GLM(y, X, exposure=np.log(exposure))\n",
        "\n",
        "def shadowed_fn(natural_log, y, X):\n",
        "    sm.GLM(y, X, exposure=natural_log(2))\n",
        "\n",
        "def real_log(y, X, exposure):\n",
        "    sm.GLM(y, X, exposure=np.log(exposure))\n",
    );
    fs::write(&file, source).expect("write python fixture");

    let report = run_xpd(
        dir.path(),
        &[
            "check",
            "--rule",
            "statsmodels/glm-logged-exposure",
            "--format",
            "json",
            "shadowed.py",
        ],
    );
    let issues = report["issues"].as_array().expect("issues array");
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0]["line"], 12);
}
