//! The compiled rules against ast-grep.

use std::collections::BTreeSet;
use std::path::PathBuf;

use rayon::prelude::*;
use xpd_lint::Scratch;
use xpd_rule_ir::CompileTier;
use xpd_testkit::corpus;
use xpd_testkit::matches::{Hit, Reference, compiled_hits};
use xpd_testkit::tree::{Outcome, compare};

struct Comparison {
    hits: usize,
    /// Each hit that only one engine reports.
    differences: Vec<String>,
}

fn compare_files(files: &[(PathBuf, String)]) -> Comparison {
    let reference = Reference::load(&corpus::repository().join("rules"));
    let compiled = xpd_rules::bundled_classification().count(CompileTier::Compiled);
    assert_eq!(reference.len(), compiled);
    let results: Vec<_> = files
        .par_iter()
        .map_init(Scratch::default, |scratch, (path, source)| {
            let expected: BTreeSet<Hit> = reference.hits(source).into_iter().collect();
            let found = compiled_hits(source, scratch);
            let hits = expected.len();
            let found: BTreeSet<Hit> = found.into_iter().collect();
            let missing = expected.difference(&found).map(|hit| ("missing", hit));
            let extra = found.difference(&expected).map(|hit| ("extra", hit));
            let differences: Vec<String> = missing
                .chain(extra)
                .map(|(side, hit)| {
                    let line = source[..hit.start].lines().count();
                    format!("{side} {}:{line} {hit:?}", path.display())
                })
                .collect();
            (hits, differences)
        })
        .collect();
    let mut comparison = Comparison {
        hits: 0,
        differences: Vec::new(),
    };
    for (hits, differences) in results {
        comparison.hits += hits;
        comparison.differences.extend(differences);
    }
    println!(
        "{} files, {} hits, {} differences",
        files.len(),
        comparison.hits,
        comparison.differences.len()
    );
    comparison
}

#[test]
fn samples_have_the_same_matches() {
    let comparison = compare_files(&corpus::samples());
    let differences = &comparison.differences;
    assert!(differences.is_empty(), "{}", differences.join("\n"));
    assert!(comparison.hits > 0);
}

#[test]
fn an_external_corpus_has_the_same_matches() {
    let Some(files) = corpus::external() else {
        return;
    };
    let same_tree = |source: &str| matches!(compare(source), Outcome::Equal);
    let files: Vec<_> = files
        .into_iter()
        .filter(|(_, source)| same_tree(source))
        .collect();
    let differences = compare_files(&files).differences;
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}
