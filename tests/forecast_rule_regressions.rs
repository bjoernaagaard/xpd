//! Behavioral regression tests for forecast unit rule fixes and utility refactors.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::{Value, json};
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

fn check_issues(root: &Path, rule: &str) -> Vec<Value> {
    let out = xpd(
        root,
        &["check", "case.py", "--rule", rule, "--format", "json"],
    );
    assert!(
        matches!(out.status.code(), Some(0 | 1)),
        "xpd check failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).expect("parse check json");
    report["issues"].as_array().expect("issues array").to_vec()
}

fn assert_unsafe_fix(rule: &str, source: &str, expected: &str) {
    let dir = TempDir::new().expect("create temp dir");
    let root = dir.path();
    fs::write(root.join("case.py"), source).expect("write source");
    let issues = check_issues(root, rule);
    assert_eq!(issues.len(), 1, "{rule}: expected 1 issue for:\n{source}");
    assert_eq!(issues[0]["fix"].as_str(), Some("unsafe"));
    assert!(issues[0]["fix_plan"].is_null());

    let out = xpd(
        root,
        &[
            "check",
            "case.py",
            "--rule",
            rule,
            "--fix",
            "--unsafe-fixes",
        ],
    );
    assert!(
        matches!(out.status.code(), Some(0 | 1)),
        "xpd fix failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let after = fs::read_to_string(root.join("case.py")).expect("read fixed source");
    assert_eq!(after, expected, "{rule} rewrite mismatch");
    let remaining = check_issues(root, rule);
    assert!(
        remaining.is_empty(),
        "{rule} did not clear after fix:\n{after}\nremaining: {remaining:?}"
    );
}

fn assert_plan_only_and_apply(
    rule: &str,
    source: &str,
    expected_kind: &str,
    answer: Option<(Value, &str)>,
) {
    let dir = TempDir::new().expect("create temp dir");
    let root = dir.path();
    fs::write(root.join("case.py"), source).expect("write source");
    let issues = check_issues(root, rule);
    assert_eq!(issues.len(), 1, "{rule}: expected 1 issue for:\n{source}");
    assert!(issues[0]["fix"].is_null(), "{rule} should not auto-fix");
    assert_eq!(issues[0]["fix_plan"].as_str(), Some(expected_kind));

    let fix_out = xpd(
        root,
        &[
            "check",
            "case.py",
            "--rule",
            rule,
            "--fix",
            "--unsafe-fixes",
        ],
    );
    assert!(matches!(fix_out.status.code(), Some(0 | 1)));
    assert_eq!(
        fs::read_to_string(root.join("case.py")).expect("read unchanged source"),
        source,
        "{rule} should refuse unsafe auto-fix"
    );

    let plan_out = xpd(
        root,
        &[
            "check", "case.py", "--rule", rule, "--plan", "--format", "json",
        ],
    );
    assert!(matches!(plan_out.status.code(), Some(0 | 1)));
    let bundle: Value = serde_json::from_slice(&plan_out.stdout).expect("parse plan json");
    let plans = bundle["plans"].as_array().expect("plans array");
    assert_eq!(plans.len(), 1, "{rule}: expected 1 plan");
    assert_eq!(plans[0]["kind"].as_str(), Some(expected_kind));

    if let Some((params, expected_after)) = answer {
        let params = if params.is_null() {
            plans[0]["candidates"][0].clone()
        } else {
            params
        };
        let answers = json!({
            "answers": [{
                "plan_id": plans[0]["plan_id"],
                "file_sha256": plans[0]["file_sha256"],
                "params": params,
            }]
        });
        fs::write(
            root.join("answers.json"),
            serde_json::to_string(&answers).expect("serialize answers"),
        )
        .expect("write answers");
        let apply_out = xpd(
            root,
            &[
                "check",
                "case.py",
                "--rule",
                rule,
                "--apply-plan",
                "answers.json",
            ],
        );
        assert!(
            apply_out.status.success(),
            "apply-plan failed: {}",
            String::from_utf8_lossy(&apply_out.stderr)
        );
        let after = fs::read_to_string(root.join("case.py")).expect("read planned source");
        assert_eq!(after, expected_after, "{rule} plan apply mismatch");
        let remaining = check_issues(root, rule);
        assert!(
            remaining.is_empty(),
            "{rule} did not clear after plan:\n{after}\nremaining: {remaining:?}"
        );
    }
}

fn assert_clean(rule: &str, source: &str) {
    let dir = TempDir::new().expect("create temp dir");
    let root = dir.path();
    fs::write(root.join("case.py"), source).expect("write source");
    let issues = check_issues(root, rule);
    assert!(
        issues.is_empty(),
        "{rule}: expected 0 issues for:\n{source}\ngot: {issues:?}"
    );
}

#[test]
fn dspy_two_step_adapter_drops_extraction_model_and_refuses_splat() {
    let rule = "dspy/deprecated-two-step-adapter";
    assert_unsafe_fix(
        rule,
        "import dspy\na = dspy.TwoStepAdapter(lm)\n",
        "import dspy\na = dspy.JSONAdapter()\n",
    );
    assert_unsafe_fix(
        rule,
        "import dspy\na = dspy.TwoStepAdapter(extraction_model=lm)\n",
        "import dspy\na = dspy.JSONAdapter()\n",
    );
    assert_unsafe_fix(
        rule,
        "import dspy\na = dspy.TwoStepAdapter(lm, callbacks=cbs)\n",
        "import dspy\na = dspy.JSONAdapter(callbacks=cbs)\n",
    );
    for source in [
        "import dspy\na = dspy.TwoStepAdapter(*args)\n",
        "import dspy\na = dspy.TwoStepAdapter(**params)\n",
        "import dspy\na = dspy.TwoStepAdapter(lm, **params)\n",
    ] {
        assert_plan_only_and_apply(
            rule,
            source,
            "replace-node",
            Some((
                json!({ "replacement": "dspy.JSONAdapter()" }),
                "import dspy\na = dspy.JSONAdapter()\n",
            )),
        );
    }
}

#[test]
fn feature_engine_periods_preserves_valid_lags_fixes_scalars_and_refuses_empty_lists() {
    let rule = "feature_engine/forecasting-nonpositive-periods";
    assert_unsafe_fix(
        rule,
        "from feature_engine.timeseries.forecasting import LagFeatures\nf = LagFeatures(periods=0)\n",
        "from feature_engine.timeseries.forecasting import LagFeatures\nf = LagFeatures(periods=1)\n",
    );
    assert_unsafe_fix(
        rule,
        "from feature_engine.timeseries.forecasting import WindowFeatures\nf = WindowFeatures(variables=[\"sales\"], window=7, periods=-1)\n",
        "from feature_engine.timeseries.forecasting import WindowFeatures\nf = WindowFeatures(variables=[\"sales\"], window=7, periods=1)\n",
    );
    assert_unsafe_fix(
        rule,
        "from feature_engine.timeseries.forecasting import LagFeatures\nf = LagFeatures(periods=[0, 1, 7])\n",
        "from feature_engine.timeseries.forecasting import LagFeatures\nf = LagFeatures(periods=[1, 7])\n",
    );
    assert_unsafe_fix(
        rule,
        "from feature_engine.timeseries.forecasting import LagFeatures\nf = LagFeatures(variables=[\"sales\"], periods=[0, 7])\n",
        "from feature_engine.timeseries.forecasting import LagFeatures\nf = LagFeatures(variables=[\"sales\"], periods=[7])\n",
    );
    assert_unsafe_fix(
        rule,
        "from feature_engine.timeseries.forecasting import LagFeatures\nf = LagFeatures(periods=[-2, 0, 1, 7])\n",
        "from feature_engine.timeseries.forecasting import LagFeatures\nf = LagFeatures(periods=[1, 7])\n",
    );
    for source in [
        "from feature_engine.timeseries.forecasting import LagFeatures\nlag = -7\nf = LagFeatures(periods=-lag)\n",
        "from feature_engine.timeseries.forecasting import WindowFeatures\nlag = -7\nf = WindowFeatures(variables=[\"sales\"], window=7, periods=-lag)\n",
        "from feature_engine.timeseries.forecasting import LagFeatures\nlag = -7\nf = LagFeatures(periods=[-lag, 3])\n",
    ] {
        assert_clean(rule, source);
    }
    for (source, replacement, expected) in [
        (
            "from feature_engine.timeseries.forecasting import LagFeatures\nlag = -7\nf = LagFeatures(periods=[0, -lag, 3])\n",
            "[-lag, 3]",
            "from feature_engine.timeseries.forecasting import LagFeatures\nlag = -7\nf = LagFeatures(periods=[-lag, 3])\n",
        ),
        (
            "from feature_engine.timeseries.forecasting import WindowFeatures\nf = WindowFeatures(periods=[0, 7])\n",
            "7",
            "from feature_engine.timeseries.forecasting import WindowFeatures\nf = WindowFeatures(periods=7)\n",
        ),
        (
            "from feature_engine.timeseries.forecasting import LagFeatures\nf = LagFeatures(periods=[0, -1])\n",
            "[1]",
            "from feature_engine.timeseries.forecasting import LagFeatures\nf = LagFeatures(periods=[1])\n",
        ),
        (
            "from feature_engine.timeseries.forecasting import LagFeatures\nf = LagFeatures(periods=[0])\n",
            "[1]",
            "from feature_engine.timeseries.forecasting import LagFeatures\nf = LagFeatures(periods=[1])\n",
        ),
        (
            "from feature_engine.timeseries.forecasting import LagFeatures\nf = LagFeatures(periods=[0, lag])\n",
            "[1]",
            "from feature_engine.timeseries.forecasting import LagFeatures\nf = LagFeatures(periods=[1])\n",
        ),
        (
            "from feature_engine.timeseries.forecasting import LagFeatures\nf = LagFeatures(periods=[0, 1, *extra])\n",
            "[1, *extra]",
            "from feature_engine.timeseries.forecasting import LagFeatures\nf = LagFeatures(periods=[1, *extra])\n",
        ),
    ] {
        assert_plan_only_and_apply(
            rule,
            source,
            "replace-node",
            Some((json!({ "replacement": replacement }), expected)),
        );
    }
}

#[test]
fn effector_find_regions_feature_none_reaches_fix_plan() {
    let rule = "effector/find-regions-feature-conflict";
    assert_unsafe_fix(
        rule,
        "import effector\nale.find_regions(\"wind\", features=\"heterogeneous\")\n",
        "import effector\nale.find_regions(None, features=\"heterogeneous\")\n",
    );
    assert_unsafe_fix(
        rule,
        "import effector\nale.find_regions(feature=\"wind\", features=\"heterogeneous\")\n",
        "import effector\nale.find_regions(features=\"heterogeneous\")\n",
    );
    assert_plan_only_and_apply(
        rule,
        "import effector\nale.find_regions()\n",
        "inject-call-arg",
        Some((
            Value::Null,
            "import effector\nale.find_regions(feature=0)\n",
        )),
    );
    assert_plan_only_and_apply(
        rule,
        "import effector\nale.find_regions(feature=None)\n",
        "inject-call-arg",
        Some((
            Value::Null,
            "import effector\nale.find_regions(feature=0)\n",
        )),
    );
    assert_plan_only_and_apply(
        rule,
        "import effector\nale.find_regions(feature=None, features=None)\n",
        "inject-call-arg",
        Some((
            Value::Null,
            "import effector\nale.find_regions(feature=0, features=None)\n",
        )),
    );
}

#[test]
fn arch_ignored_max_lags_skips_expected_to_raise() {
    let rule = "arch/arch-ignored-argument";
    let dir = TempDir::new().expect("create temp dir");
    let root = dir.path();
    fs::write(
        root.join("case.py"),
        "import pytest\nfrom arch.unitroot import ADF\nwith pytest.raises(TypeError):\n    ADF(y, lags=4, max_lags=2.5)\n",
    )
    .expect("write raises case");
    assert!(check_issues(root, rule).is_empty());

    assert_unsafe_fix(
        rule,
        "from arch.unitroot import ADF\nADF(y, lags=4, max_lags=12)\n",
        "from arch.unitroot import ADF\nADF(y, lags=4)\n",
    );
}

#[test]
fn category_encoders_randomized_true_without_sigma_uses_plan() {
    let rule = "category_encoders/removed-in-category-encoders";
    assert_unsafe_fix(
        rule,
        "import category_encoders as ce\nce.LeaveOneOutEncoder(randomized=True, sigma=0.05)\n",
        "import category_encoders as ce\nce.LeaveOneOutEncoder(sigma=0.05)\n",
    );
    assert_unsafe_fix(
        rule,
        "import category_encoders as ce\nce.LeaveOneOutEncoder(randomized=False)\n",
        "import category_encoders as ce\nce.LeaveOneOutEncoder()\n",
    );
    assert_plan_only_and_apply(
        rule,
        "import category_encoders as ce\nce.LeaveOneOutEncoder(randomized=True)\n",
        "replace-call-args",
        Some((
            Value::Null,
            "import category_encoders as ce\nce.LeaveOneOutEncoder(sigma=0.05)\n",
        )),
    );
}

#[test]
fn refactored_arch_result_and_coreforecast_holds_preserve_scope() {
    let dir = TempDir::new().expect("create temp dir");
    let root = dir.path();
    fs::write(
        root.join("case.py"),
        "from arch import arch_model\nm1 = arch_model(y)\nm2 = arch_model(y)\nr = m1.fit()\nr = m2.fit()\nr.forecast(horizon=2, method=\"bad\")\n",
    )
    .expect("write rebind case");
    assert!(check_issues(root, "arch/arch-unknown-option").is_empty());

    fs::write(
        root.join("case.py"),
        "import numpy as np\nfrom coreforecast.grouped_array import GroupedArray\nclass Other: pass\nOther(values, np.array([3, 10]))\nGroupedArray(values, np.array([3, 10]))\n",
    )
    .expect("write coreforecast case");
    let issues = check_issues(root, "coreforecast/indptr-missing-zero");
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0]["line"].as_u64(), Some(5));
}
