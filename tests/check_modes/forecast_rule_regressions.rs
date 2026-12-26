//! Behavioral regression tests for forecast unit rule fixes and utility refactors.

use super::{TempDir, Value, file, json, read, report, rows, write, xpd};

struct FixBatch<'a> {
    source: &'a str,
    expected: &'a str,
    count: usize,
}

struct PlanBatch<'a> {
    source: &'a str,
    expected_kind: &'a str,
    answers: &'a [Value],
    expected: &'a str,
}

fn verify_rule_cases(
    rule: &str,
    fix: Option<&FixBatch<'_>>,
    clean: Option<&str>,
    plan: Option<&PlanBatch<'_>>,
) {
    let dir = TempDir::new().expect("create temp dir");
    let root = dir.path();
    let mut all_targets = Vec::new();
    let mut fix_targets = Vec::new();
    if let Some(batch) = fix {
        write(root, "fix_cases.py", batch.source);
        all_targets.push("fix_cases.py");
        fix_targets.push("fix_cases.py");
    }
    if let Some(source) = clean {
        write(root, "clean_cases.py", source);
        all_targets.push("clean_cases.py");
    }
    if let Some(batch) = plan {
        write(root, "plan_cases.py", batch.source);
        all_targets.push("plan_cases.py");
        fix_targets.push("plan_cases.py");
    }

    let initial = report(
        xpd(root)
            .env_remove("VIRTUAL_ENV")
            .arg("check")
            .args(&all_targets)
            .args(["--rule", rule]),
        &[0, 1],
    );
    let initial_issues = rows(&initial, "issues");
    if let Some(batch) = fix {
        let fix_issues: Vec<_> = initial_issues
            .iter()
            .filter(|issue| file(issue) == "fix_cases.py")
            .collect();
        assert_eq!(
            fix_issues.len(),
            batch.count,
            "{rule}: expected {} fix issues: {initial}",
            batch.count
        );
        for issue in fix_issues {
            assert_eq!(issue["fix"].as_str(), Some("unsafe"), "{rule}: {issue}");
            assert!(issue["fix_plan"].is_null(), "{rule}: {issue}");
        }
    }
    if clean.is_some() {
        let clean_issues: Vec<_> = initial_issues
            .iter()
            .filter(|issue| file(issue) == "clean_cases.py")
            .collect();
        assert!(
            clean_issues.is_empty(),
            "{rule}: expected 0 clean issues, got: {clean_issues:?}"
        );
    }
    if let Some(batch) = plan {
        let plan_issues: Vec<_> = initial_issues
            .iter()
            .filter(|issue| file(issue) == "plan_cases.py")
            .collect();
        assert_eq!(
            plan_issues.len(),
            batch.answers.len(),
            "{rule}: expected {} plan issues: {initial}",
            batch.answers.len()
        );
        for issue in plan_issues {
            assert!(
                issue["fix"].is_null(),
                "{rule} should not auto-fix: {issue}"
            );
            assert_eq!(
                issue["fix_plan"].as_str(),
                Some(batch.expected_kind),
                "{rule}: {issue}"
            );
        }
    }

    if !fix_targets.is_empty() {
        let fixed = report(
            xpd(root)
                .env_remove("VIRTUAL_ENV")
                .arg("check")
                .args(&fix_targets)
                .args(["--rule", rule, "--fix", "--unsafe-fixes"]),
            &[0, 1],
        );
        let remaining = rows(&fixed, "issues");
        if let Some(batch) = fix {
            let after = read(root, "fix_cases.py");
            assert_eq!(after, batch.expected, "{rule} rewrite mismatch");
            assert!(
                remaining.iter().all(|issue| file(issue) != "fix_cases.py"),
                "{rule} did not clear after fix:\n{after}\nremaining: {fixed}"
            );
        }
        if let Some(batch) = plan {
            assert_eq!(
                read(root, "plan_cases.py"),
                batch.source,
                "{rule} should refuse unsafe auto-fix"
            );
            assert_eq!(
                remaining
                    .iter()
                    .filter(|issue| file(issue) == "plan_cases.py")
                    .count(),
                batch.answers.len(),
                "{rule}: expected plan cases intact after --fix: {fixed}"
            );
        }
    }

    if let Some(batch) = plan {
        let bundle = report(
            xpd(root).env_remove("VIRTUAL_ENV").args([
                "check",
                "plan_cases.py",
                "--rule",
                rule,
                "--plan",
            ]),
            &[0, 1],
        );
        let mut plan_items: Vec<&Value> = rows(&bundle, "plans").iter().collect();
        plan_items.sort_by_key(|item| item["line"].as_u64().unwrap_or(0));
        assert_eq!(
            plan_items.len(),
            batch.answers.len(),
            "{rule}: expected {} plans: {bundle}",
            batch.answers.len()
        );
        let answers: Vec<Value> = plan_items
            .into_iter()
            .zip(batch.answers)
            .map(|(item, param)| {
                assert_eq!(
                    item["kind"].as_str(),
                    Some(batch.expected_kind),
                    "{rule}: {item}"
                );
                let params = if param.is_null() {
                    &item["candidates"][0]
                } else {
                    param
                };
                json!({
                    "plan_id": item["plan_id"],
                    "file_sha256": item["file_sha256"],
                    "params": params,
                })
            })
            .collect();
        write(
            root,
            "answers.json",
            &json!({ "answers": answers }).to_string(),
        );
        let apply_out = xpd(root)
            .env_remove("VIRTUAL_ENV")
            .args([
                "check",
                "plan_cases.py",
                "--rule",
                rule,
                "--apply-plan",
                "answers.json",
            ])
            .output()
            .expect("run apply-plan");
        assert!(
            apply_out.status.success(),
            "apply-plan failed: {}",
            String::from_utf8_lossy(&apply_out.stderr)
        );
        let after = read(root, "plan_cases.py");
        assert_eq!(after, batch.expected, "{rule} plan apply mismatch");
        let recheck = report(
            xpd(root)
                .env_remove("VIRTUAL_ENV")
                .args(["check", "plan_cases.py", "--rule", rule]),
            &[0, 1],
        );
        assert!(
            rows(&recheck, "issues").is_empty(),
            "{rule} did not clear after plan:\n{after}\nremaining: {recheck}"
        );
    }
}

#[test]
fn dspy_two_step_adapter_drops_extraction_model_and_refuses_splat() {
    let plan_answers = [
        json!({ "replacement": "dspy.JSONAdapter()" }),
        json!({ "replacement": "dspy.JSONAdapter()" }),
        json!({ "replacement": "dspy.JSONAdapter()" }),
    ];
    verify_rule_cases(
        "dspy/deprecated-two-step-adapter",
        Some(&FixBatch {
            source: "import dspy\na = dspy.TwoStepAdapter(lm)\nb = dspy.TwoStepAdapter(extraction_model=lm)\nc = dspy.TwoStepAdapter(lm, callbacks=cbs)\n",
            expected: "import dspy\na = dspy.JSONAdapter()\nb = dspy.JSONAdapter()\nc = dspy.JSONAdapter(callbacks=cbs)\n",
            count: 3,
        }),
        None,
        Some(&PlanBatch {
            source: "import dspy\na = dspy.TwoStepAdapter(*args)\nb = dspy.TwoStepAdapter(**params)\nc = dspy.TwoStepAdapter(lm, **params)\n",
            expected_kind: "replace-node",
            answers: &plan_answers,
            expected: "import dspy\na = dspy.JSONAdapter()\nb = dspy.JSONAdapter()\nc = dspy.JSONAdapter()\n",
        }),
    );
}

#[test]
fn feature_engine_periods_preserves_valid_lags_fixes_scalars_and_refuses_empty_lists() {
    let plan_answers = [
        json!({ "replacement": "7" }),
        json!({ "replacement": "[1]" }),
        json!({ "replacement": "[1]" }),
        json!({ "replacement": "[1]" }),
        json!({ "replacement": "[1, *extra]" }),
        json!({ "replacement": "[-lag, 3]" }),
    ];
    verify_rule_cases(
        "feature_engine/forecasting-nonpositive-periods",
        Some(&FixBatch {
            source: "\
from feature_engine.timeseries.forecasting import LagFeatures, WindowFeatures
f1 = LagFeatures(periods=0)
f2 = WindowFeatures(variables=[\"sales\"], window=7, periods=-1)
f3 = LagFeatures(periods=[0, 1, 7])
f4 = LagFeatures(variables=[\"sales\"], periods=[0, 7])
f5 = LagFeatures(periods=[-2, 0, 1, 7])
",
            expected: "\
from feature_engine.timeseries.forecasting import LagFeatures, WindowFeatures
f1 = LagFeatures(periods=1)
f2 = WindowFeatures(variables=[\"sales\"], window=7, periods=1)
f3 = LagFeatures(periods=[1, 7])
f4 = LagFeatures(variables=[\"sales\"], periods=[7])
f5 = LagFeatures(periods=[1, 7])
",
            count: 5,
        }),
        Some(
            "\
from feature_engine.timeseries.forecasting import LagFeatures, WindowFeatures
lag = -7
f1 = LagFeatures(periods=-lag)
f2 = WindowFeatures(variables=[\"sales\"], window=7, periods=-lag)
f3 = LagFeatures(periods=[-lag, 3])
",
        ),
        Some(&PlanBatch {
            source: "\
from feature_engine.timeseries.forecasting import LagFeatures, WindowFeatures
f1 = WindowFeatures(periods=[0, 7])
f2 = LagFeatures(periods=[0, -1])
f3 = LagFeatures(periods=[0])
f4 = LagFeatures(periods=[0, lag])
f5 = LagFeatures(periods=[0, 1, *extra])
lag = -7
f6 = LagFeatures(periods=[0, -lag, 3])
",
            expected_kind: "replace-node",
            answers: &plan_answers,
            expected: "\
from feature_engine.timeseries.forecasting import LagFeatures, WindowFeatures
f1 = WindowFeatures(periods=7)
f2 = LagFeatures(periods=[1])
f3 = LagFeatures(periods=[1])
f4 = LagFeatures(periods=[1])
f5 = LagFeatures(periods=[1, *extra])
lag = -7
f6 = LagFeatures(periods=[-lag, 3])
",
        }),
    );
}

#[test]
fn effector_find_regions_feature_none_reaches_fix_plan() {
    let plan_answers = [Value::Null, Value::Null, Value::Null];
    verify_rule_cases(
        "effector/find-regions-feature-conflict",
        Some(&FixBatch {
            source: "import effector\nale.find_regions(\"wind\", features=\"heterogeneous\")\nale.find_regions(feature=\"wind\", features=\"heterogeneous\")\n",
            expected: "import effector\nale.find_regions(None, features=\"heterogeneous\")\nale.find_regions(features=\"heterogeneous\")\n",
            count: 2,
        }),
        None,
        Some(&PlanBatch {
            source: "import effector\nale.find_regions()\nale.find_regions(feature=None)\nale.find_regions(feature=None, features=None)\n",
            expected_kind: "inject-call-arg",
            answers: &plan_answers,
            expected: "import effector\nale.find_regions(feature=0)\nale.find_regions(feature=0)\nale.find_regions(feature=0, features=None)\n",
        }),
    );
}

#[test]
fn arch_ignored_max_lags_skips_expected_to_raise() {
    verify_rule_cases(
        "arch/arch-ignored-argument",
        Some(&FixBatch {
            source: "from arch.unitroot import ADF\nADF(y, lags=4, max_lags=12)\n",
            expected: "from arch.unitroot import ADF\nADF(y, lags=4)\n",
            count: 1,
        }),
        Some(
            "import pytest\nfrom arch.unitroot import ADF\nwith pytest.raises(TypeError):\n    ADF(y, lags=4, max_lags=2.5)\n",
        ),
        None,
    );
}

#[test]
fn category_encoders_randomized_true_without_sigma_uses_plan() {
    let plan_answers = [Value::Null];
    verify_rule_cases(
        "category_encoders/removed-in-category-encoders",
        Some(&FixBatch {
            source: "import category_encoders as ce\nce.LeaveOneOutEncoder(randomized=False)\n",
            expected: "import category_encoders as ce\nce.LeaveOneOutEncoder()\n",
            count: 1,
        }),
        None,
        Some(&PlanBatch {
            source: "import category_encoders as ce\nce.LeaveOneOutEncoder(randomized=True)\n",
            expected_kind: "replace-call-args",
            answers: &plan_answers,
            expected: "import category_encoders as ce\nce.LeaveOneOutEncoder(sigma=0.05)\n",
        }),
    );
}

#[test]
fn refactored_arch_result_and_coreforecast_holds_preserve_scope() {
    let dir = TempDir::new().expect("create temp dir");
    let root = dir.path();
    write(
        root,
        "arch_case.py",
        "from arch import arch_model\nm1 = arch_model(y)\nm2 = arch_model(y)\nr = m1.fit()\nr = m2.fit()\nr.forecast(horizon=2, method=\"bad\")\n",
    );
    write(
        root,
        "coreforecast_case.py",
        "import numpy as np\nfrom coreforecast.grouped_array import GroupedArray\nclass Other: pass\nOther(values, np.array([3, 10]))\nGroupedArray(values, np.array([3, 10]))\n",
    );
    let data = report(
        xpd(root).env_remove("VIRTUAL_ENV").args([
            "check",
            "arch_case.py",
            "coreforecast_case.py",
            "--rule",
            "arch/arch-unknown-option",
            "--rule",
            "coreforecast/indptr-missing-zero",
        ]),
        &[0, 1],
    );
    let issues = rows(&data, "issues");
    assert_eq!(issues.len(), 1, "{data}");
    assert_eq!(file(&issues[0]), "coreforecast_case.py");
    assert_eq!(issues[0]["rule"], "indptr-missing-zero");
    assert_eq!(issues[0]["line"].as_u64(), Some(5));
}

#[test]
fn rolling_fix_excludes_the_current_value_but_zero_and_negative_shifts_do_not() {
    let source = r#"a = s.rolling(4).mean()
b = s.rolling("3D").mean()
c = s.shift(0).rolling(4).mean()
d = s.shift(-1).rolling(4).mean()
e = s.shift(2).rolling(4).mean()
"#;
    let dir = super::project("", &[("features.py", source)]);
    let result = super::check(
        dir.path(),
        &[
            "features.py",
            "--rule",
            "feature-engineering/rolling-includes-current",
            "--fix",
            "--unsafe-fixes",
        ],
    );
    assert_eq!(result["fixed"], 2);
    let lines: Vec<_> = rows(&result, "issues")
        .iter()
        .map(|issue| &issue["line"])
        .collect();
    assert_eq!(lines, [&json!(3), &json!(4)]);
    let written = read(dir.path(), "features.py");
    assert!(written.starts_with(
        "a = s.shift(1).rolling(4).mean()\nb = s.rolling(\"3D\", closed=\"left\").mean()"
    ));
}
