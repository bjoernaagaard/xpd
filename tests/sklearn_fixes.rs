//! Regression tests for scikit-learn rule fixes, plans, and parameterized utilities.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;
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

fn check_json(root: &Path, args: &[&str]) -> Value {
    let out = xpd(root, args);
    assert!(
        matches!(out.status.code(), Some(0 | 1)),
        "xpd failed: status={:?}\nstdout={}\nstderr={}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    serde_json::from_slice(&out.stdout).expect("parse xpd json")
}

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
    let dir = TempDir::new().expect("create temp dir");
    let root = dir.path();
    let sample = root.join("scoring.py");

    for (bad, expected) in SCORER_REWRITES {
        let source = format!(
            "from sklearn.model_selection import cross_val_score\ncross_val_score(model, X, y, scoring={bad})\n"
        );
        fs::write(&sample, &source).expect("write scoring.py");
        let fixed_report = check_json(
            root,
            &[
                "check",
                "scoring.py",
                "--rule",
                "sklearn/unknown-scoring-name",
                "--fix",
                "--unsafe-fixes",
                "--format",
                "json",
            ],
        );
        assert_eq!(fixed_report["fixed"], 1, "expected one fix for {bad}");
        let rewritten = fs::read_to_string(&sample).expect("read scoring.py");
        assert!(
            rewritten.contains(&format!("scoring={expected}")),
            "expected {bad} -> {expected}, got:\n{rewritten}"
        );
        let recheck = check_json(
            root,
            &[
                "check",
                "scoring.py",
                "--rule",
                "sklearn/unknown-scoring-name",
                "--format",
                "json",
            ],
        );
        let remaining = recheck["issues"].as_array().expect("issues array");
        assert!(
            remaining.is_empty(),
            "expected zero diagnostics after fixing {bad} -> {expected}, got: {remaining:#?}"
        );
    }

    let valid = "from sklearn.metrics import get_scorer\nfrom sklearn.model_selection import cross_val_score, cross_validate\ncross_val_score(model, X, y, scoring=\"neg_brier_score\")\ncross_validate(model, X, y, scoring=[\"accuracy\", \"roc_auc\", \"d2_brier_score\"])\nget_scorer(\"neg_mean_squared_error\")\n";
    fs::write(&sample, valid).expect("write valid scoring.py");
    let report = check_json(
        root,
        &[
            "check",
            "scoring.py",
            "--rule",
            "sklearn/unknown-scoring-name",
            "--format",
            "json",
        ],
    );
    assert!(
        report["issues"]
            .as_array()
            .expect("issues array")
            .is_empty(),
        "valid scorer names should not report diagnostics: {report:#?}"
    );
}

#[test]
fn multiline_lasso_and_enet_path_preserves_n_alphas() {
    let dir = TempDir::new().expect("create temp dir");
    let root = dir.path();
    let sample = root.join("paths.py");

    for func in ["lasso_path", "enet_path"] {
        let source = format!(
            "from sklearn.linear_model import {func}\n{func}(\n    X,\n    y,\n    n_alphas=50,\n    alphas=None,\n)\n"
        );
        fs::write(&sample, &source).expect("write paths.py");
        let report = check_json(
            root,
            &[
                "check",
                "paths.py",
                "--rule",
                "sklearn/deprecated-in-sklearn",
                "--fix",
                "--unsafe-fixes",
                "--format",
                "json",
            ],
        );
        assert_eq!(report["fixed"], 1, "expected safe fix for {func}");
        let rewritten = fs::read_to_string(&sample).expect("read paths.py");
        assert!(
            rewritten.contains(&format!("{func}(X, y, alphas=50)")),
            "expected alphas=50 preserved for {func}, got:\n{rewritten}"
        );
        assert!(
            !rewritten.contains("alphas=100") && !rewritten.contains("n_alphas"),
            "must not fall back to alphas=100 or leave n_alphas for {func}:\n{rewritten}"
        );
        let recheck = check_json(
            root,
            &[
                "check",
                "paths.py",
                "--rule",
                "sklearn/deprecated-in-sklearn",
                "--format",
                "json",
            ],
        );
        assert!(
            recheck["issues"]
                .as_array()
                .expect("issues array")
                .is_empty(),
            "expected clean recheck for {func}, got: {recheck:#?}"
        );
    }

    let commented = "from sklearn.linear_model import lasso_path\nlasso_path(\n    X,\n    y,\n    # keep 50 alphas\n    n_alphas=50,\n    alphas=None,\n)\n";
    fs::write(&sample, commented).expect("write commented paths.py");
    let report = check_json(
        root,
        &[
            "check",
            "paths.py",
            "--rule",
            "sklearn/deprecated-in-sklearn",
            "--fix",
            "--unsafe-fixes",
            "--format",
            "json",
        ],
    );
    assert_eq!(report["fixed"], 0);
    let after = fs::read_to_string(&sample).expect("read commented paths.py");
    assert_eq!(after, commented, "commented call must not drop n_alphas=50");
    let plans = check_json(
        root,
        &[
            "check",
            "--plan",
            "--rule",
            "sklearn/deprecated-in-sklearn",
            "paths.py",
        ],
    );
    let plan_list = plans["plans"].as_array().expect("plans array");
    assert_eq!(plan_list.len(), 1);
    assert_eq!(plan_list[0]["kind"], "replace-node");
}

#[test]
fn manual_importance_loop_plans_match_loop_kind() {
    let dir = TempDir::new().expect("create temp dir");
    let root = dir.path();
    let sample = root.join("importance.py");
    let source = concat!(
        "import numpy as np\n",
        "from sklearn.linear_model import Ridge\n",
        "def pfi(est, X, y, rng):\n",
        "    for j in range(X.shape[1]):\n",
        "        Xp = X.copy()\n",
        "        Xp[:, j] = rng.permutation(Xp[:, j])\n",
        "        est.score(Xp, y)\n",
        "def pdp(est, X, grid):\n",
        "    for v in grid:\n",
        "        Xt = X.copy()\n",
        "        Xt[:, 0] = v\n",
        "        est.predict(Xt)\n",
        "def loco(df, groups, features, est):\n",
        "    for group in groups:\n",
        "        cols = [c for c in features if c not in group]\n",
        "        est.fit(df[cols], df[\"y\"])\n",
    );
    fs::write(&sample, source).expect("write importance.py");
    let report = check_json(
        root,
        &[
            "check",
            "--plan",
            "--rule",
            "sklearn/manual-importance-loop",
            "importance.py",
        ],
    );
    let plans = report["plans"].as_array().expect("plans array");
    assert_eq!(plans.len(), 3, "expected 3 plans, got: {plans:#?}");
    let contracts: Vec<&str> = plans
        .iter()
        .map(|p| {
            p["evidence"]["contract"]
                .as_str()
                .expect("plan contract string")
        })
        .collect();
    assert!(
        contracts[0].contains("permutation_importance"),
        "expected permutation_importance contract for PFI loop: {:?}",
        contracts[0]
    );
    assert!(
        contracts[1].contains("partial_dependence")
            && !contracts[1].contains("permutation_importance"),
        "expected partial_dependence contract for grid-value loop: {:?}",
        contracts[1]
    );
    assert!(
        contracts[2].contains("loco") && !contracts[2].contains("permutation_importance"),
        "expected LOCO contract for drop-and-refit loop: {:?}",
        contracts[2]
    );
}

#[test]
fn parameterized_sklearn_utils_preserve_import_scope() {
    let dir = TempDir::new().expect("create temp dir");
    let root = dir.path();

    let non_sklearn_mse = root.join("non_sklearn_mse.py");
    fs::write(
        &non_sklearn_mse,
        "from sklearn.metrics import accuracy_score\nfrom torchmetrics import mean_squared_error\nmean_squared_error(y_true, y_pred, squared=False)\n",
    )
    .expect("write non_sklearn_mse.py");
    let report = check_json(
        root,
        &[
            "check",
            "non_sklearn_mse.py",
            "--rule",
            "sklearn/removed-metric-api",
            "--format",
            "json",
        ],
    );
    assert!(
        report["issues"]
            .as_array()
            .expect("issues array")
            .is_empty(),
        "unrelated mean_squared_error must not match: {report:#?}"
    );

    let sklearn_mse = root.join("sklearn_mse.py");
    fs::write(
        &sklearn_mse,
        "from sklearn.metrics import RocCurveDisplay, accuracy_score, mean_squared_error\nmean_squared_error(y_true, y_pred, squared=False)\n",
    )
    .expect("write sklearn_mse.py");
    let report = check_json(
        root,
        &[
            "check",
            "sklearn_mse.py",
            "--rule",
            "sklearn/removed-metric-api",
            "--format",
            "json",
        ],
    );
    assert_eq!(report["issues"].as_array().expect("issues array").len(), 1);

    let non_sklearn_pipe = root.join("non_sklearn_pipe.py");
    fs::write(
        &non_sklearn_pipe,
        "from sklearn.pipeline import make_union\nfrom xfeat import Pipeline\nPipeline([a(), b()])\n",
    )
    .expect("write non_sklearn_pipe.py");
    let report = check_json(
        root,
        &[
            "check",
            "non_sklearn_pipe.py",
            "--rule",
            "sklearn/pipeline-step-form",
            "--format",
            "json",
        ],
    );
    assert!(
        report["issues"]
            .as_array()
            .expect("issues array")
            .is_empty(),
        "unrelated Pipeline must not match: {report:#?}"
    );

    let sklearn_pipe = root.join("sklearn_pipe.py");
    fs::write(
        &sklearn_pipe,
        "from sklearn.preprocessing import StandardScaler\nfrom sklearn.pipeline import make_union, Pipeline\nPipeline([a(), b()])\n",
    )
    .expect("write sklearn_pipe.py");
    let report = check_json(
        root,
        &[
            "check",
            "sklearn_pipe.py",
            "--rule",
            "sklearn/pipeline-step-form",
            "--format",
            "json",
        ],
    );
    assert_eq!(report["issues"].as_array().expect("issues array").len(), 1);
}
