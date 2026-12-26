//! Regression tests for `verify_fixes` plan-clearance checks (S10-03).

use std::path::Path;

use super::{FileResult, verify_file_plans};
use crate::catalog::{Catalog, Filters};
use crate::fix_safety::Applicability;
use crate::scan::ScanCache;
use crate::settings::Settings;
use crate::source::File;
use crate::style::Style;

fn verify_rule_plans_in_memory(pack: &str, rule: &str, source: &str) -> FileResult {
    let filters = Filters {
        rules: vec![format!("{pack}/{rule}")],
        severity: None,
    };
    let catalog =
        Catalog::embedded_filtered(None, Style::Default, &filters).expect("load embedded catalog");
    let cache = ScanCache::new(&catalog);
    let settings = Settings::default();
    let file = File {
        path: Path::new("example.py"),
        disk: None,
    };
    let mut result = FileResult::default();
    verify_file_plans(
        Path::new("."),
        file,
        source,
        &cache,
        &settings,
        Applicability::Unsafe,
        &mut result,
    );
    result
}

#[test]
fn s10_03_receiver_scoped_insert_before_clears_per_occurrence() {
    let source = "from fippy import Explainer\n\ne1 = Explainer(model_1)\ne1.loco()\ne2 = Explainer(model_2)\ne2.loco()\n";
    let result = verify_rule_plans_in_memory("fippy", "loco-missing-set-y-train", source);
    assert_eq!(result.plans_verified, 2, "both explainer plans must verify");
    assert!(
        result.failures.is_empty(),
        "receiver-scoped InsertStatementBefore must not fail PlanNotCleared: {:?}",
        result
            .failures
            .iter()
            .map(|f| f.detail.as_str())
            .collect::<Vec<_>>()
    );
}

#[test]
fn s10_03_file_wide_insert_before_still_verifies_when_other_doc_activates() {
    let source = "from sklearn.linear_model import Ridge\nfrom sklearn.model_selection import cross_val_score\n\nest = Ridge()\nest.set_fit_request(sample_weight=True)\ncross_val_score(est, X, y, groups=g)\n";
    let result = verify_rule_plans_in_memory("sklearn", "metadata-routing", source);
    assert_eq!(result.plans_verified, 1);
    assert!(
        result.failures.is_empty(),
        "file-wide InsertStatementBefore should clear its own plan: {:?}",
        result
            .failures
            .iter()
            .map(|f| f.detail.as_str())
            .collect::<Vec<_>>()
    );
}
