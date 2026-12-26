//! Behavioral regression tests for `SciPy` pack rules, fixes and fix plans.
use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

fn xpd_json(root: &Path, args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_xpd"))
        .current_dir(root)
        .env_remove("VIRTUAL_ENV")
        .env("XDG_CONFIG_HOME", root.join(".config"))
        .args(args)
        .output()
        .unwrap();
    assert!(
        matches!(output.status.code(), Some(0 | 1)),
        "{args:?}: {output:?}"
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn check_rule(root: &Path, rule: &str, file: &str) -> Vec<Value> {
    let report = xpd_json(root, &["check", "--rule", rule, "--format", "json", file]);
    report["issues"].as_array().unwrap().clone()
}

fn plan_rule(root: &Path, rule: &str, file: &str) -> Vec<Value> {
    let report = xpd_json(root, &["check", "--rule", rule, "--plan", file]);
    report["plans"].as_array().unwrap().clone()
}

#[test]
fn log_of_special_reports_and_fixes_bare_factorial() {
    let dir = tempfile::tempdir().unwrap();
    let no_gammaln = dir.path().join("no_gammaln.py");
    fs::write(
        &no_gammaln,
        "import numpy as np\nfrom scipy.special import factorial\nx = np.log(factorial(n))\ny = np.log(factorial(5, exact=True))\n",
    )
    .unwrap();
    let issues = check_rule(dir.path(), "scipy/log-of-special", "no_gammaln.py");
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!(issues[0]["line"], 3);

    let with_gammaln = dir.path().join("with_gammaln.py");
    fs::write(
        &with_gammaln,
        "import numpy as np\nfrom scipy.special import factorial, gammaln\nx = np.log(factorial(n))\n",
    )
    .unwrap();
    let fixed = xpd_json(
        dir.path(),
        &[
            "check",
            "--rule",
            "scipy/log-of-special",
            "--fix",
            "--unsafe-fixes",
            "--format",
            "json",
            "with_gammaln.py",
        ],
    );
    assert_eq!(fixed["fixed"], 1, "{fixed:?}");
    let after = fs::read_to_string(&with_gammaln).unwrap();
    assert!(after.contains("x = gammaln(n + 1)"), "{after}");
    assert!(check_rule(dir.path(), "scipy/log-of-special", "with_gammaln.py").is_empty());
}

#[test]
fn lombscargle_distinguishes_fourth_and_fifth_positionals_and_keeps_examples_clean() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("case.py"),
        "from scipy import signal\nsignal.lombscargle(t, y, w, True)\nsignal.lombscargle(t, y, w, False, True)\n",
    )
    .unwrap();
    let issues = check_rule(dir.path(), "scipy/deprecated-argument", "case.py");
    assert_eq!(issues.len(), 2, "{issues:?}");
    let msg_four = issues.iter().find(|issue| issue["line"] == 2).unwrap()["message"]
        .as_str()
        .unwrap();
    assert!(msg_four.contains("precenter"), "{msg_four}");
    assert!(!msg_four.contains("normalize="), "{msg_four}");

    let msg_five = issues.iter().find(|issue| issue["line"] == 3).unwrap()["message"]
        .as_str()
        .unwrap();
    assert!(msg_five.contains("precenter"), "{msg_five}");
    assert!(msg_five.contains("normalize="), "{msg_five}");

    let plans = plan_rule(dir.path(), "scipy/deprecated-argument", "case.py");
    assert_eq!(plans.len(), 2, "{plans:?}");
    for (idx, plan) in plans.iter().enumerate() {
        let example = plan["evidence"]["example"].as_str().unwrap();
        assert!(!example.contains("precenter="), "{example}");
        let name = format!("example_{idx}.py");
        fs::write(
            dir.path().join(&name),
            format!("from scipy import signal\n{example}\n"),
        )
        .unwrap();
        let recheck = check_rule(dir.path(), "scipy/deprecated-argument", &name);
        assert!(recheck.is_empty(), "{example} triggered {recheck:?}");
    }
}

#[test]
fn mstats_basic_import_move_targets_scipy_stats_mstats() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("case.py");
    fs::write(
        &path,
        "import scipy.stats.mstats_basic as mb\nimport scipy.stats.mstats_extras\n",
    )
    .unwrap();
    let fixed = xpd_json(
        dir.path(),
        &[
            "check",
            "--rule",
            "scipy/deprecated-in-scipy",
            "--fix",
            "--unsafe-fixes",
            "--format",
            "json",
            "case.py",
        ],
    );
    assert_eq!(fixed["fixed"], 2, "{fixed:?}");
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "import scipy.stats.mstats as mb\nimport scipy.stats.mstats\n"
    );
    assert!(check_rule(dir.path(), "scipy/deprecated-in-scipy", "case.py").is_empty());
}

#[test]
fn distance_matrix_plans_offer_cdist_without_minkowski() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("case.py"),
        "import scipy.spatial\nfrom scipy.spatial import distance_matrix\nd = scipy.spatial.distance_matrix(x, y)\n",
    )
    .unwrap();
    let plans = plan_rule(dir.path(), "scipy/deprecated-in-scipy", "case.py");
    assert_eq!(plans.len(), 2, "{plans:?}");
    for plan in &plans {
        let text = plan.to_string();
        assert!(!text.contains("minkowski"), "{text}");
        assert!(text.contains("cdist"), "{text}");
    }
}

#[test]
fn private_module_fallback_respects_rebinding_and_import_shadowing() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("rebound.py"),
        "from scipy import constants\nconstants = load()\nx = constants.codata.nope\n",
    )
    .unwrap();
    assert!(check_rule(dir.path(), "scipy/deprecated-in-scipy", "rebound.py").is_empty());

    fs::write(
        dir.path().join("shadowed.py"),
        "import scipy.stats\nfrom mylib import scipy\nx = scipy.stats.stats.nope\n",
    )
    .unwrap();
    assert!(check_rule(dir.path(), "scipy/deprecated-in-scipy", "shadowed.py").is_empty());

    fs::write(
        dir.path().join("live.py"),
        "from scipy import constants\nx = constants.codata.nope\n",
    )
    .unwrap();
    assert_eq!(
        check_rule(dir.path(), "scipy/deprecated-in-scipy", "live.py").len(),
        1
    );
}

#[test]
fn cumulative_trapezoid_allows_signed_zero_and_unknown_unary_initial() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("case.py"),
        "\
from scipy.integrate import cumulative_trapezoid
cumulative_trapezoid(y, initial=-0.0)
cumulative_trapezoid(y, initial=-0)
cumulative_trapezoid(y, initial=+0)
cumulative_trapezoid(y, initial=+0.0)
cumulative_trapezoid(y, initial=-0e5)
cumulative_trapezoid(y, initial=-x)
cumulative_trapezoid(y, initial=-1)
cumulative_trapezoid(y, initial=-1.5)
cumulative_trapezoid(y, initial=+1)
",
    )
    .unwrap();
    let issues = check_rule(dir.path(), "scipy/removed-keyword", "case.py");
    let lines: Vec<u64> = issues
        .iter()
        .map(|issue| issue["line"].as_u64().unwrap())
        .collect();
    assert_eq!(lines, vec![8, 9, 10], "{issues:?}");
}

#[test]
fn spdiags_plan_includes_dia_array_choice() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("case.py"),
        "from scipy import sparse\nm = sparse.spdiags(d, 0, 3, 3)\n",
    )
    .unwrap();
    let plans = plan_rule(dir.path(), "scipy/sparse-matrix-api", "case.py");
    assert_eq!(plans.len(), 1, "{plans:?}");
    let choices = plans[0]["holes"][0]["choices"].as_array().unwrap();
    assert!(
        choices.iter().any(|choice| choice == "dia_array"),
        "{choices:?}"
    );
}

#[test]
fn special_complement_wording_and_comment_guard() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("case.py"),
        "from scipy import special\nfrom scipy.special import erf\na = 1 - special.erf(x)\nb = 1 - special.ndtr(x)\nc = (1  # keep me\n     - erf(x))\nd = 1 - erf(x)\n",
    )
    .unwrap();
    let issues = check_rule(dir.path(), "scipy/special-complement", "case.py");
    let lines: Vec<u64> = issues
        .iter()
        .map(|issue| issue["line"].as_u64().unwrap())
        .collect();
    assert_eq!(lines, vec![3, 4, 7], "{issues:?}");
    for issue in &issues {
        let message = issue["message"].as_str().unwrap();
        assert!(!message.contains("In the runs that lost"), "{message}");
    }
}
