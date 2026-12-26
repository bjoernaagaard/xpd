use super::{Value, answer, apply, json, only, plans, project, read, report, rows, xpd};

#[test]
fn shap_linear_explainer_perturbation_selects_matching_masker() {
    let dir = project(
        "",
        &[(
            "explainers.py",
            r#"import shap

def make(model, X, mode):
    a = shap.LinearExplainer(model, X, feature_perturbation="correlation_dependent")
    b = shap.LinearExplainer(model, masker=X, feature_perturbation="correlation_dependent")
    c = shap.LinearExplainer(model, X, feature_perturbation="interventional")
    d = shap.LinearExplainer(model, masker=X, feature_perturbation="interventional")
    e = shap.LinearExplainer(model, shap.maskers.Impute(X), feature_perturbation="correlation_dependent")
    f = shap.LinearExplainer(model, X, feature_perturbation=mode)
    return a, b, c, d, e, f
"#,
        )],
    );
    let root = dir.path();
    let rule = "shap/linear-explainer-deprecated-perturbation";

    let fix_report = report(
        xpd(root).args([
            "check",
            "explainers.py",
            "--rule",
            rule,
            "--fix",
            "--unsafe-fixes",
        ]),
        &[0],
    );
    assert_eq!(fix_report["fixed"], 5, "{fix_report}");
    assert_eq!(rows(&fix_report, "issues").len(), 1, "{fix_report}");

    let rewritten = read(root, "explainers.py");
    for (expected, reason) in [
        (
            "a = shap.LinearExplainer(model, shap.maskers.Impute(X))",
            "positional correlation_dependent must use Impute",
        ),
        (
            "b = shap.LinearExplainer(model, masker=shap.maskers.Impute(X))",
            "masker= correlation_dependent must use Impute",
        ),
        (
            "c = shap.LinearExplainer(model, shap.maskers.Independent(X))",
            "positional interventional must use Independent",
        ),
        (
            "d = shap.LinearExplainer(model, masker=shap.maskers.Independent(X))",
            "masker= interventional must use Independent",
        ),
        (
            "e = shap.LinearExplainer(model, shap.maskers.Impute(X))",
            "explicit masker must be kept while dropping feature_perturbation",
        ),
        (
            "f = shap.LinearExplainer(model, X, feature_perturbation=mode)",
            "dynamic feature_perturbation must not be guessed automatically",
        ),
    ] {
        assert!(rewritten.contains(expected), "{reason}:\n{rewritten}");
    }

    let plan_data = plans(root, "explainers.py", rule);
    let plan = only(&plan_data, "plans");
    assert_eq!(plan["kind"], "replace-node");
    assert_eq!(plan["candidates"], json!([]));
}

#[test]
fn sklego_decay_estimator_plan_omits_bogus_decay_default() {
    let dir = project(
        "",
        &[(
            "decay.py",
            r#"from sklearn.linear_model import Ridge
from sklego.meta import DecayEstimator

exp_model = DecayEstimator(Ridge(), decay=0.9, decay_func="exponential")
lin_model = DecayEstimator(Ridge(), decay=0.9, decay_func="linear")
"#,
        )],
    );
    let root = dir.path();
    let rule = "sklego/removed-in-sklego";

    let plan_data = plans(root, "decay.py", rule);
    let plan_list = rows(&plan_data, "plans");
    assert_eq!(plan_list.len(), 2, "{plan_data}");
    for plan in plan_list {
        assert_eq!(plan["kind"], "replace-node");
        assert_eq!(plan["candidates"], json!([]));
        assert!(plan["holes"][0].get("default").is_none());
        let example = plan["evidence"]["example"].as_str().unwrap();
        assert!(
            example.contains("decay_rate") && !example.contains("\"decay\""),
            "unexpected plan example: {example}"
        );
    }

    let linear_plan = plan_list.iter().find(|plan| plan["line"] == 5).unwrap();
    let out = apply(
        root,
        "decay.py",
        &["--rule", rule],
        &[answer(
            linear_plan,
            &json!({
                "replacement": r#"DecayEstimator(Ridge(), decay_func="linear", decay_kwargs={"min_value": 0.1, "max_value": 1.0})"#
            }),
        )],
    );
    assert!(out.status.success(), "{out:?}");
    let applied: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(applied["applied"], 1, "{applied}");

    let recheck = report(xpd(root).args(["check", "decay.py", "--rule", rule]), &[1]);
    assert_eq!(only(&recheck, "issues")["line"], 4, "{recheck}");
}

#[test]
fn skfolio_panel_inactive_policy_excludes_zero_for_field_categorical() {
    let dir = project(
        "",
        &[(
            "panel.py",
            r#"from skfolio.containers import Field2D, FieldCategorical, InactivePolicy

cat = FieldCategorical(values=[[0, -1]], levels=["a"], inactive_policy="zero")
num = Field2D(values=[[0.1, 0.0]], inactive_policy="bad")
"#,
        )],
    );
    let root = dir.path();
    let rule = "skfolio/skfolio-panel-inactive-policy";

    let plan_data = plans(root, "panel.py", rule);
    let plan_list = rows(&plan_data, "plans");
    assert_eq!(plan_list.len(), 2, "{plan_data}");

    let cat_plan = plan_list.iter().find(|plan| plan["line"] == 3).unwrap();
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

    let num_plan = plan_list.iter().find(|plan| plan["line"] == 4).unwrap();
    assert_eq!(num_plan["kind"], "choose-kwarg-enum");
    assert_eq!(
        num_plan["holes"][0]["choices"],
        json!([
            "InactivePolicy.MISSING",
            "InactivePolicy.IGNORE",
            "InactivePolicy.ZERO"
        ])
    );

    let out = apply(
        root,
        "panel.py",
        &["--rule", rule],
        &[answer(
            cat_plan,
            &json!({ "value": "InactivePolicy.MISSING" }),
        )],
    );
    assert!(out.status.success(), "{out:?}");
    let applied: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(applied["applied"], 1, "{applied}");

    let recheck = report(xpd(root).args(["check", "panel.py", "--rule", rule]), &[1]);
    assert_eq!(only(&recheck, "issues")["line"], 4, "{recheck}");
}

#[test]
fn statsmodels_glm_logged_exposure_respects_shadowed_aliases() {
    let dir = project(
        "",
        &[(
            "shadowed.py",
            "from math import log as natural_log\nimport numpy as np\nimport statsmodels.api as sm\n\ndef shadowed_mod(np, y, X, exposure):\n    sm.GLM(y, X, exposure=np.log(exposure))\n\ndef shadowed_fn(natural_log, y, X):\n    sm.GLM(y, X, exposure=natural_log(2))\n\ndef real_log(y, X, exposure):\n    sm.GLM(y, X, exposure=np.log(exposure))\n",
        )],
    );
    let data = report(
        xpd(dir.path()).args([
            "check",
            "shadowed.py",
            "--rule",
            "statsmodels/glm-logged-exposure",
        ]),
        &[0],
    );
    assert_eq!(only(&data, "issues")["line"], 12, "{data}");
}

#[test]
fn mapie_changes_the_method_and_supplies_only_missing_confidence_in_one_fix() {
    let source = r#"from mapie.risk_control import MultiLabelClassificationController
a = MultiLabelClassificationController(f, risk="precision", method="crc")
b = MultiLabelClassificationController(f, method="ltt", confidence_level=0.8)
c = MultiLabelClassificationController(f, method="ltt")
"#;
    let dir = project("", &[("risk.py", source)]);
    let result = super::check(
        dir.path(),
        &[
            "risk.py",
            "--rule",
            "mapie/risk-control-method",
            "--fix",
            "--unsafe-fixes",
        ],
    );
    assert_eq!(result["fixed"], 3);
    assert!(rows(&result, "issues").is_empty());
    let written = read(dir.path(), "risk.py");
    assert!(written.contains(r#"method="ltt", confidence_level=0.9"#));
    assert!(written.contains(r#"method="rcps", confidence_level=0.8"#));
    assert!(written.contains(r#"method="rcps", confidence_level=0.9"#));
}
