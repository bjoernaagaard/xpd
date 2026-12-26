//! The compiled rules against ast-grep.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use bit_set::BitSet;
use rayon::prelude::*;
use xpd_lint::Scratch;
use xpd_rule_ir::CompileTier;
use xpd_rules::bundled_linter;
use xpd_testkit::corpus;
use xpd_testkit::matches::{Hit, Reference, compiled_hits_for_packs, gated_packs};

struct Comparison {
    hits: usize,
    /// Each hit that only one engine reports.
    differences: Vec<String>,
}

fn packs_for_sample(path: &Path, samples_root: &Path, source: &str) -> BitSet {
    let linter = bundled_linter();
    let relative = path.strip_prefix(samples_root).unwrap_or(path);
    let mut components = relative.components();
    let first = components.next();
    if components.next().is_none() {
        return linter.packs(|_| true);
    }
    let mut packs = gated_packs(source);
    if let Some(Component::Normal(folder)) = first
        && let Some(pack) = folder.to_str()
    {
        packs.union_with(&linter.packs(|name| name == pack));
    }
    packs
}

fn compare_files(files: &[(PathBuf, String)]) -> Comparison {
    let repo = corpus::repository();
    let samples_root = repo.join("samples");
    let reference = Reference::load(&repo.join("rules"));
    let compiled = xpd_rules::bundled_classification().count(CompileTier::Compiled);
    assert_eq!(reference.len(), compiled);
    let results: Vec<_> = files
        .par_iter()
        .map_init(Scratch::default, |scratch, (path, source)| {
            let packs = packs_for_sample(path, &samples_root, source);
            let expected: BTreeSet<Hit> = reference
                .hits_for_packs(source, &packs)
                .into_iter()
                .collect();
            let found = compiled_hits_for_packs(source, &packs, scratch);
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
