use super::{only, project, read, report, rows, write, xpd};

const SCORER_REWRITES: &[(&str, &str)] = &[
    ("\"brier_score_loss\"", "\"neg_brier_score\""),
    ("'brier_score_loss'", "'neg_brier_score'"),
    ("\"brier_score\"", "\"neg_brier_score\""),
    ("\"accuracy_score\"", "\"accuracy\""),
    ("\"average_precision_score\"", "\"average_precision\""),
    ("\"balanced_accuracy_score\"", "\"balanced_accuracy\""),
    ("\"explained_variance_score\"", "\"explained_variance\""),
    ("\"f1_score\"", "\"f1\""),
    ("\"jaccard_score\"", "\"jaccard\""),
    ("\"precision_score\"", "\"precision\""),
    ("\"r2_score\"", "\"r2\""),
    ("\"recall_score\"", "\"recall\""),
    ("\"roc_auc_score\"", "\"roc_auc\""),
    ("\"top_k_accuracy_score\"", "\"top_k_accuracy\""),
    ("\"mean_squared_error\"", "\"neg_mean_squared_error\""),
    ("\"log_loss\"", "\"neg_log_loss\""),
];

#[test]
fn unknown_scoring_name_fixes_clear_and_retain_valid_names() {
    let dir = project("", &[]);
    let root = dir.path();
    let rule = "sklearn/unknown-scoring-name";

    for (bad, expected) in SCORER_REWRITES {
        let source = format!(
            "from sklearn.model_selection import cross_val_score\ncross_val_score(model, X, y, scoring={bad})\n"
        );
        write(root, "scoring.py", &source);
        let fixed = report(
            xpd(root).env_remove("VIRTUAL_ENV").args([
                "check",
                "scoring.py",
                "--rule",
                rule,
                "--fix",
                "--unsafe-fixes",
            ]),
            &[0],
        );
        assert_eq!(fixed["fixed"], 1, "expected one fix for {bad}: {fixed}");
        let rewritten = read(root, "scoring.py");
        assert!(
            rewritten.contains(&format!("scoring={expected}")),
            "expected {bad} -> {expected}, got:\n{rewritten}"
        );
        let recheck = report(
            xpd(root)
                .env_remove("VIRTUAL_ENV")
                .args(["check", "scoring.py", "--rule", rule]),
            &[0],
        );
        assert!(
            rows(&recheck, "issues").is_empty(),
            "expected zero diagnostics after fixing {bad} -> {expected}, got: {recheck:#}"
        );
    }

    write(
        root,
        "scoring.py",
        r#"from sklearn.metrics import get_scorer
from sklearn.model_selection import cross_val_score, cross_validate
cross_val_score(model, X, y, scoring="neg_brier_score")
cross_validate(model, X, y, scoring=["accuracy", "roc_auc", "d2_brier_score"])
get_scorer("neg_mean_squared_error")
"#,
    );
    let data = report(
        xpd(root)
            .env_remove("VIRTUAL_ENV")
            .args(["check", "scoring.py", "--rule", rule]),
        &[0],
    );
    assert!(
        rows(&data, "issues").is_empty(),
        "valid scorer names should not report diagnostics: {data:#}"
    );
}

#[test]
fn multiline_lasso_and_enet_path_preserves_n_alphas() {
    let dir = project("", &[]);
    let root = dir.path();
    let rule = "sklearn/deprecated-in-sklearn";

    for func in ["lasso_path", "enet_path"] {
        let source = format!(
            "from sklearn.linear_model import {func}\n{func}(\n    X,\n    y,\n    n_alphas=50,\n    alphas=None,\n)\n"
        );
        write(root, "paths.py", &source);
        let fixed = report(
            xpd(root).env_remove("VIRTUAL_ENV").args([
                "check",
                "paths.py",
                "--rule",
                rule,
                "--fix",
                "--unsafe-fixes",
            ]),
            &[0],
        );
        assert_eq!(fixed["fixed"], 1, "expected safe fix for {func}: {fixed}");
        let rewritten = read(root, "paths.py");
        assert!(
            rewritten.contains(&format!("{func}(X, y, alphas=50)")),
            "expected alphas=50 preserved for {func}, got:\n{rewritten}"
        );
        assert!(
            !rewritten.contains("alphas=100") && !rewritten.contains("n_alphas"),
            "must not fall back to alphas=100 or leave n_alphas for {func}:\n{rewritten}"
        );
        let recheck = report(
            xpd(root)
                .env_remove("VIRTUAL_ENV")
                .args(["check", "paths.py", "--rule", rule]),
            &[0],
        );
        assert!(
            rows(&recheck, "issues").is_empty(),
            "expected clean recheck for {func}, got: {recheck:#}"
        );
    }

    let commented = "from sklearn.linear_model import lasso_path\nlasso_path(\n    X,\n    y,\n    # keep 50 alphas\n    n_alphas=50,\n    alphas=None,\n)\n";
    write(root, "paths.py", commented);
    let fixed = report(
        xpd(root).env_remove("VIRTUAL_ENV").args([
            "check",
            "paths.py",
            "--rule",
            rule,
            "--fix",
            "--unsafe-fixes",
        ]),
        &[0],
    );
    assert_eq!(fixed["fixed"], 0, "{fixed}");
    assert_eq!(
        read(root, "paths.py"),
        commented,
        "commented call must not drop n_alphas=50"
    );
    let plan_data = report(
        xpd(root)
            .env_remove("VIRTUAL_ENV")
            .args(["check", "paths.py", "--plan", "--rule", rule]),
        &[0],
    );
    assert_eq!(only(&plan_data, "plans")["kind"], "replace-node");
}

#[test]
fn manual_importance_loop_plans_match_loop_kind() {
    let dir = project(
        "",
        &[(
            "importance.py",
            r#"import numpy as np
from sklearn.linear_model import Ridge
def pfi(est, X, y, rng):
    for j in range(X.shape[1]):
        Xp = X.copy()
        Xp[:, j] = rng.permutation(Xp[:, j])
        est.score(Xp, y)
def pdp(est, X, grid):
    for v in grid:
        Xt = X.copy()
        Xt[:, 0] = v
        est.predict(Xt)
def loco(df, groups, features, est):
    for group in groups:
        cols = [c for c in features if c not in group]
        est.fit(df[cols], df["y"])
"#,
        )],
    );
    let data = report(
        xpd(dir.path()).env_remove("VIRTUAL_ENV").args([
            "check",
            "importance.py",
            "--plan",
            "--rule",
            "sklearn/manual-importance-loop",
        ]),
        &[0],
    );
    let plan_list = rows(&data, "plans");
    assert_eq!(plan_list.len(), 3, "expected 3 plans, got: {plan_list:#?}");
    for (plan, expected, forbidden) in [
        (&plan_list[0], "permutation_importance", None),
        (
            &plan_list[1],
            "partial_dependence",
            Some("permutation_importance"),
        ),
        (&plan_list[2], "loco", Some("permutation_importance")),
    ] {
        let contract = plan["evidence"]["contract"].as_str().unwrap();
        assert!(
            contract.contains(expected),
            "expected {expected} contract: {contract:?}"
        );
        if let Some(bad) = forbidden {
            assert!(
                !contract.contains(bad),
                "unexpected {bad} in contract: {contract:?}"
            );
        }
    }
}

#[test]
fn parameterized_sklearn_utils_preserve_import_scope() {
    let dir = project("", &[]);
    let root = dir.path();

    for (name, rule, source, expected_count, exit_code) in [
        (
            "non_sklearn_mse.py",
            "sklearn/removed-metric-api",
            "from sklearn.metrics import accuracy_score\nfrom torchmetrics import mean_squared_error\nmean_squared_error(y_true, y_pred, squared=False)\n",
            0,
            0,
        ),
        (
            "sklearn_mse.py",
            "sklearn/removed-metric-api",
            "from sklearn.metrics import RocCurveDisplay, accuracy_score, mean_squared_error\nmean_squared_error(y_true, y_pred, squared=False)\n",
            1,
            1,
        ),
        (
            "non_sklearn_pipe.py",
            "sklearn/pipeline-step-form",
            "from sklearn.pipeline import make_union\nfrom xfeat import Pipeline\nPipeline([a(), b()])\n",
            0,
            0,
        ),
        (
            "sklearn_pipe.py",
            "sklearn/pipeline-step-form",
            "from sklearn.preprocessing import StandardScaler\nfrom sklearn.pipeline import make_union, Pipeline\nPipeline([a(), b()])\n",
            1,
            1,
        ),
    ] {
        write(root, name, source);
        let data = report(
            xpd(root)
                .env_remove("VIRTUAL_ENV")
                .args(["check", name, "--rule", rule]),
            &[exit_code],
        );
        assert_eq!(
            rows(&data, "issues").len(),
            expected_count,
            "{name}: {data:#}"
        );
    }
}
