//! Regression tests for `verify_fixes` plan-clearance checks (S10-03).

use std::path::Path;
use std::str::FromStr;

use super::{FileResult, ShardSpec, verify_file_plans};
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

#[test]
fn shard_spec_parses_valid_specs() {
    assert_eq!(
        ShardSpec::from_str("1/1").expect("1/1"),
        ShardSpec { index: 1, total: 1 }
    );
    assert_eq!(
        ShardSpec::from_str("1/3").expect("1/3"),
        ShardSpec { index: 1, total: 3 }
    );
    assert_eq!(
        ShardSpec::from_str("2/3").expect("2/3"),
        ShardSpec { index: 2, total: 3 }
    );
    assert_eq!(
        ShardSpec::from_str("3/3").expect("3/3"),
        ShardSpec { index: 3, total: 3 }
    );
    assert!(ShardSpec { index: 1, total: 3 }.is_primary());
    assert!(!ShardSpec { index: 2, total: 3 }.is_primary());
}

#[test]
fn shard_spec_rejects_invalid_specs() {
    for invalid in [
        "0/3", "4/3", "1/0", "0/0", "abc", "", "1", "1/2/3", "-1/3", "1/", "/3",
    ] {
        assert!(
            ShardSpec::from_str(invalid).is_err(),
            "expected '{invalid}' to be rejected"
        );
    }
}

#[test]
fn shard_spec_partitions_paths_disjointly_and_completely() {
    let paths: Vec<String> = (0..60)
        .map(|i| format!("samples/pack_{}/module_{i}.py", i % 7))
        .collect();
    for total in [1_usize, 2, 3, 5] {
        let shards: Vec<ShardSpec> = (1..=total)
            .map(|index| ShardSpec { index, total })
            .collect();
        let mut counts = vec![0_usize; total];
        for path in &paths {
            let p = Path::new(path);
            let owners: Vec<usize> = shards
                .iter()
                .filter(|spec| spec.includes_path(p))
                .map(|spec| spec.index)
                .collect();
            assert_eq!(
                owners.len(),
                1,
                "path '{path}' must belong to exactly one shard out of {total}, got {owners:?}"
            );
            counts[owners[0] - 1] += 1;
        }
        assert_eq!(counts.iter().sum::<usize>(), paths.len());
        assert!(
            counts.iter().all(|&c| c > 0),
            "every shard should receive paths for total={total}, got {counts:?}"
        );
    }
}

#[test]
fn shard_spec_partitions_indices_disjointly_and_completely() {
    for total in [1_usize, 2, 3, 5] {
        let shards: Vec<ShardSpec> = (1..=total)
            .map(|index| ShardSpec { index, total })
            .collect();
        let mut seen = Vec::new();
        for item_index in 0..50 {
            let owners: Vec<usize> = shards
                .iter()
                .filter(|spec| spec.includes_index(item_index))
                .map(|spec| spec.index)
                .collect();
            assert_eq!(
                owners.len(),
                1,
                "index {item_index} must belong to exactly one shard out of {total}"
            );
            seen.push(item_index);
        }
        assert_eq!(seen.len(), 50);
    }
}
