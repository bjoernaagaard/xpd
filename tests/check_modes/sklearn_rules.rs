use super::{file, only, project, read, report, rows, xpd};
use std::fmt::Write as _;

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
    let mut bad_source = String::from("from sklearn.model_selection import cross_val_score\n");
    let mut expected_bad = String::from("from sklearn.model_selection import cross_val_score\n");
    for (bad, expected) in SCORER_REWRITES {
        writeln!(bad_source, "cross_val_score(model, X, y, scoring={bad})").unwrap();
        writeln!(
            expected_bad,
            "cross_val_score(model, X, y, scoring={expected})"
        )
        .unwrap();
    }
    let good_source = r#"from sklearn.metrics import get_scorer
from sklearn.model_selection import cross_val_score, cross_validate
cross_val_score(model, X, y, scoring="neg_brier_score")
cross_validate(model, X, y, scoring=["accuracy", "roc_auc", "d2_brier_score"])
get_scorer("neg_mean_squared_error")
"#;
    let dir = project("", &[("bad.py", &bad_source), ("good.py", good_source)]);
    let root = dir.path();
    let rule = "sklearn/unknown-scoring-name";

    let fixed = report(
        xpd(root).env_remove("VIRTUAL_ENV").args([
            "check",
            "bad.py",
            "good.py",
            "--rule",
            rule,
            "--fix",
            "--unsafe-fixes",
        ]),
        &[0],
    );
    assert_eq!(
        fixed["fixed"],
        SCORER_REWRITES.len(),
        "expected {} fixes: {fixed}",
        SCORER_REWRITES.len()
    );
    assert!(
        rows(&fixed, "issues").is_empty(),
        "expected zero diagnostics after fix and on valid scorer names: {fixed:#}"
    );
    assert_eq!(read(root, "bad.py"), expected_bad);
    assert_eq!(read(root, "good.py"), good_source);
}

#[test]
fn multiline_lasso_and_enet_path_preserves_n_alphas() {
    let lasso = "from sklearn.linear_model import lasso_path\nlasso_path(\n    X,\n    y,\n    n_alphas=50,\n    alphas=None,\n)\n";
    let enet = "from sklearn.linear_model import enet_path\nenet_path(\n    X,\n    y,\n    n_alphas=50,\n    alphas=None,\n)\n";
    let commented = "from sklearn.linear_model import lasso_path\nlasso_path(\n    X,\n    y,\n    # keep 50 alphas\n    n_alphas=50,\n    alphas=None,\n)\n";
    let dir = project(
        "",
        &[
            ("lasso.py", lasso),
            ("enet.py", enet),
            ("commented.py", commented),
        ],
    );
    let root = dir.path();
    let rule = "sklearn/deprecated-in-sklearn";

    let fixed = report(
        xpd(root).env_remove("VIRTUAL_ENV").args([
            "check",
            "lasso.py",
            "enet.py",
            "commented.py",
            "--rule",
            rule,
            "--fix",
            "--unsafe-fixes",
        ]),
        &[0],
    );
    assert_eq!(fixed["fixed"], 2, "expected 2 safe fixes: {fixed}");
    let remaining: Vec<_> = rows(&fixed, "issues").iter().map(file).collect();
    assert_eq!(remaining, ["commented.py"], "{fixed:#}");

    for (name, func) in [("lasso.py", "lasso_path"), ("enet.py", "enet_path")] {
        let rewritten = read(root, name);
        assert!(
            rewritten.contains(&format!("{func}(X, y, alphas=50)")),
            "expected alphas=50 preserved for {func}, got:\n{rewritten}"
        );
        assert!(
            !rewritten.contains("alphas=100") && !rewritten.contains("n_alphas"),
            "must not fall back to alphas=100 or leave n_alphas for {func}:\n{rewritten}"
        );
    }
    assert_eq!(
        read(root, "commented.py"),
        commented,
        "commented call must not drop n_alphas=50"
    );

    let plan_data = report(
        xpd(root).env_remove("VIRTUAL_ENV").args([
            "check",
            "commented.py",
            "--plan",
            "--rule",
            rule,
        ]),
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
    let dir = project(
        "",
        &[
            (
                "non_sklearn_mse.py",
                "from sklearn.metrics import accuracy_score\nfrom torchmetrics import mean_squared_error\nmean_squared_error(y_true, y_pred, squared=False)\n",
            ),
            (
                "sklearn_mse.py",
                "from sklearn.metrics import RocCurveDisplay, accuracy_score, mean_squared_error\nmean_squared_error(y_true, y_pred, squared=False)\n",
            ),
            (
                "non_sklearn_pipe.py",
                "from sklearn.pipeline import make_union\nfrom xfeat import Pipeline\nPipeline([a(), b()])\n",
            ),
            (
                "sklearn_pipe.py",
                "from sklearn.preprocessing import StandardScaler\nfrom sklearn.pipeline import make_union, Pipeline\nPipeline([a(), b()])\n",
            ),
        ],
    );
    let data = report(
        xpd(dir.path()).env_remove("VIRTUAL_ENV").args([
            "check",
            ".",
            "--rule",
            "sklearn/removed-metric-api",
            "--rule",
            "sklearn/pipeline-step-form",
        ]),
        &[1],
    );
    let mut hits: Vec<_> = rows(&data, "issues")
        .iter()
        .map(|issue| (file(issue), issue["rule"].as_str().unwrap()))
        .collect();
    hits.sort_unstable();
    assert_eq!(
        hits,
        [
            ("sklearn_mse.py", "removed-metric-api"),
            ("sklearn_pipe.py", "pipeline-step-form"),
        ],
        "{data:#}"
    );
}

#[test]
fn group_splitters_request_groups_but_do_not_request_sample_weights() {
    let source = r#"import sklearn
from sklearn.model_selection import GroupKFold, cross_val_score
sklearn.set_config(enable_metadata_routing=True)
cross_val_score(model, X, y, groups=g, cv=GroupKFold(3))
cross_val_score(model, X, y, params={"groups": g, "sample_weight": w}, cv=GroupKFold(3))
"#;
    let dir = project("", &[("routing.py", source)]);
    let result = super::check(
        dir.path(),
        &[
            "routing.py",
            "--rule",
            "sklearn/metadata-routing",
            "--fix",
            "--unsafe-fixes",
        ],
    );
    assert_eq!(result["fixed"], 1);
    assert_eq!(
        read(dir.path(), "routing.py"),
        source.replace("groups=g", r#"params={"groups": g}"#)
    );
    let issues = rows(&result, "issues");
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0]["line"], 5);
}
