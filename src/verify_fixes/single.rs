//! Checks every fix of a file alone, before other fixes can hide what it leaves behind.

use std::path::{Path, PathBuf};

use rayon::prelude::*;
use xpd_fix::{Batch, Finding, Recheck, Rejection, Verifier};

use super::{Failure, FileResult, Kind, Report};
use crate::fix_safety::Applicability;
use crate::scan::{Found, ReportMode, ScanCache};
use crate::settings::Settings;
use crate::source::File;

/// The rule of a fix and the rule of the finding that it leaves.
pub(super) type Pair = (&'static str, &'static str);

/// Matches the fix of each rule.
const ANY_FIX: &str = "*";

/// Findings that are right after the fix: the old code had the problem too, in a form that the rule
/// does not match, or the new code has a shorter form. A pair that no sample needs fails the check
/// of `samples`, so both lists only hold what is still true.
const FOLLOW_UPS: &[(Pair, &str)] = &[
    (
        (ANY_FIX, "optimize/repeated-call"),
        "the new call equals another call of the function, as the right code in a sample does",
    ),
    (
        ("arch/arch-ignored-argument", "arch/arch-unseeded-draws"),
        "the ignored argument looked like a seed",
    ),
    (
        ("dspy/deprecated-react-v2", "dspy/unbounded-react-iters"),
        "the old class had no limit either",
    ),
    (
        ("numpy/deprecated-in-numpy-2", "numpy/legacy-random"),
        "both functions draw from the global state",
    ),
    (
        ("numpy/legacy-random", "pymoo/unseeded-run"),
        "pymoo ignores the global seed, so the run had no seed",
    ),
    (
        ("numpy/log-of-product", "numpy/expm1-log1p"),
        "a sum of logarithms can use log1p",
    ),
    (
        ("numpy/per-value-comprehension", "numpy/builtin-on-array"),
        "list() was around the loop already",
    ),
    (
        (
            "optimize/materialized-for-one",
            "python/pass-through-function",
        ),
        "the function now only calls min",
    ),
    (
        ("pandas/apply-condition", "numpy/where-shortcut"),
        "np.where(condition, 1, 0) has a shorter form",
    ),
    (
        ("pandas/apply-date-method", "pandas/object-dates"),
        "both forms make a column of date objects",
    ),
    (
        ("pandas/column-loop", "python/comprehension-among-arguments"),
        "the names of the columns come from a comprehension",
    ),
    (
        ("pandas/filter-ladder", "pandas/lambda-in-assign"),
        "each lambda can become pd.col",
    ),
    (
        ("pandas/matplotlib-on-frame", "plotly/box-plot-ink"),
        "the chart is now a Plotly chart, which has its own rules",
    ),
    (
        ("pandas/matplotlib-on-frame", "plotly/default-template"),
        "the chart is now a Plotly chart, which has its own rules",
    ),
    (
        (
            "pandas/plot-without-plotly-backend",
            "plotly/default-template",
        ),
        "the chart is now a Plotly chart, which has its own rules",
    ),
    (
        ("pymoo/ignored-problem-keyword", "pymoo/evaluate-indexing"),
        "pymoo ignored the keyword, so _evaluate indexed the wrong axis before too",
    ),
    (
        ("python/repeated-block", "pandas/column-loop"),
        "the blocks were a loop over columns, written out",
    ),
    (
        (
            "python/strptime-without-fromisoformat",
            "python/pass-through-function",
        ),
        "the function now only calls date.fromisoformat",
    ),
    (
        ("sklearn/manual-accuracy", "python/pass-through-function"),
        "the function now only calls accuracy_score",
    ),
];

/// Fixes that are wrong or stop halfway. The port of each fixer to `xpd_fix` corrects it and takes
/// it out of this list.
const KNOWN_WRONG: &[(Pair, &str)] = &[
    (
        (
            "feature-engineering/rolling-includes-current",
            "feature-engineering/rolling-includes-current",
        ),
        "the rule also reports the shifted input that its fix writes",
    ),
    (
        ("mapie/risk-control-method", "mapie/risk-control-method"),
        "the new method needs confidence_level, which only the next fix adds",
    ),
    (
        ("numpy/legacy-random", "sklearn/missing-random-state"),
        "the estimators drew from the global seed that the fix removes",
    ),
    (
        ("numpy/slice-fill-loop", "optimize/repeated-mask"),
        "the fix writes one mask twice",
    ),
    (
        ("pandas/frame-column-write", "pandas/frame-column-write"),
        "the fix takes only the first column of the run when the next ones read it",
    ),
    (
        ("sklearn/metadata-routing", "sklearn/metadata-routing"),
        "the new params need set_fit_request, which the fix does not add",
    ),
];

/// Lints one file with the rules of a [`ScanCache`].
struct FileRecheck<'a, 'c> {
    disk: Option<&'a Path>,
    cache: &'a ScanCache<'c>,
    settings: &'a Settings,
    /// The file before its fixes. Every fix is compared with it, so it is linted once.
    original: &'a str,
    earlier: Vec<Finding>,
}

impl Recheck for FileRecheck<'_, '_> {
    fn findings(&self, path: &Path, text: &str) -> Vec<Finding> {
        if text == self.original {
            return self.earlier.clone();
        }
        let file = File {
            path,
            disk: self.disk,
        };
        let tree = crate::syntax::parse_as(text, crate::source::language_of(path));
        let mode = ReportMode::AllFindings;
        let linted = (self.cache).report_parsed(file, text, &tree, self.settings, mode);
        linted.found.iter().map(finding).collect()
    }
}

fn finding(found: &Found) -> Finding {
    Finding {
        rule: found.id().to_string(),
        severity: found.raw_issue().severity,
        range: found.range.clone(),
    }
}

fn listed() -> impl Iterator<Item = Pair> {
    FOLLOW_UPS.iter().chain(KNOWN_WRONG).map(|(pair, _)| *pair)
}

fn known(fix: &str, left: &str) -> Option<Pair> {
    let mut pairs = listed();
    pairs.find(|pair| (pair.0 == fix || pair.0 == ANY_FIX) && pair.1 == left)
}

/// Applies each fix of `original` alone and checks the text that it makes. Returns `false`, without a
/// check, when `cache` lacks a rule that one of these texts needs.
pub(super) fn verify(
    file: File<'_>,
    original: &str,
    cache: &ScanCache<'_>,
    settings: &Settings,
    allowed: Applicability,
    loaded: &mut (dyn FnMut(&str) -> bool + Send),
    result: &mut FileResult,
) -> bool {
    let linted = cache.report(file, original, settings);
    let recheck = FileRecheck {
        disk: file.disk,
        cache,
        settings,
        original,
        earlier: linted.found.iter().map(finding).collect(),
    };
    let proposals = linted.proposals(allowed);
    let fixed: Vec<_> = (proposals.par_iter())
        .map(|(found, fix)| {
            let mut batch = Batch::default();
            batch.push(fix);
            (found, batch.apply(original))
        })
        .collect();
    let mut complete = true;
    for (_, after) in &fixed {
        complete &= loaded(after);
    }
    if !complete {
        return false;
    }
    let checked: Vec<_> = (fixed.par_iter())
        .map(|(found, after)| {
            let origin = finding(found);
            let files = [(file.path, original, Some(after.as_str()))];
            let rejections = Verifier::new(&recheck).verify(&origin, &files);
            let line = found.raw_issue().position.map_or(0, |at| at.line);
            (origin.rule, line, rejections)
        })
        .collect();
    for (rule, line, rejections) in checked {
        for rejection in rejections {
            let pair = match &rejection {
                Rejection::Syntax { .. } => None,
                Rejection::NotCleared { rule: left, .. }
                | Rejection::Introduced { rule: left, .. } => known(&rule, left),
            };
            if let Some(pair) = pair {
                *result.follow_ups.entry(pair).or_default() += 1;
                continue;
            }
            result.failures.push(Failure {
                file: file.path.to_owned(),
                kind: Kind::Rejected,
                detail: format!("the fix of {rule} at line {line} is wrong alone: {rejection}"),
            });
        }
    }
    true
}

/// Reports each listed pair that no fix needed.
pub(super) fn report_unused(report: &mut Report) {
    for (fix, left) in listed() {
        if !report.seen_follow_ups.contains(&(fix, left)) {
            report.push_failure(Failure {
                file: PathBuf::from(file!()),
                kind: Kind::UnusedFollowUp,
                detail: format!("no fix of {fix} leaves {left} now, so remove it from the list"),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{Catalog, Filters};
    use crate::style::Style;

    fn check(rules: &[&str], source: &str) -> FileResult {
        let filters = Filters {
            rules: rules.iter().map(|rule| (*rule).to_owned()).collect(),
            severity: None,
        };
        let catalog = Catalog::embedded_filtered(None, Style::Default, &filters).unwrap();
        let file = File {
            path: Path::new("example.py"),
            disk: None,
        };
        let mut result = FileResult::default();
        verify(
            file,
            source,
            &ScanCache::new(&catalog),
            &Settings::default(),
            Applicability::Unsafe,
            &mut |_| true,
            &mut result,
        );
        result
    }

    #[test]
    fn a_fix_waits_for_the_rules_that_its_text_needs() {
        let filters = Filters {
            rules: vec!["scipy/ckdtree".to_owned()],
            severity: None,
        };
        let catalog = Catalog::embedded_filtered(None, Style::Default, &filters).unwrap();
        let file = File {
            path: Path::new("example.py"),
            disk: None,
        };
        let source = "from scipy.spatial import cKDTree\n\ntree = cKDTree(points)\n";
        let mut asked = Vec::new();
        let mut result = FileResult::default();
        let complete = verify(
            file,
            source,
            &ScanCache::new(&catalog),
            &Settings::default(),
            Applicability::Unsafe,
            &mut |after| {
                asked.push(after.to_owned());
                false
            },
            &mut result,
        );
        assert!(!complete && result.failures.is_empty());
        assert!(matches!(&asked[..], [after] if after.contains("tree = KDTree(points)")));
    }

    #[test]
    fn trees_of_other_functions_do_not_repeat_a_removed_keyword() {
        let source = "from scipy.spatial import cKDTree\n\n\n\
            def f(points):\n    tree = cKDTree(points)\n    return tree.query(points, n_jobs=2)\n\n\n\
            def g(points):\n    tree = cKDTree(points)\n    return tree.query(points)\n";
        let result = check(&["scipy/ckdtree", "scipy/removed-keyword"], source);
        assert!(result.failures.is_empty());
    }

    #[test]
    fn a_right_fix_passes_and_a_listed_one_is_counted() {
        let product = "import numpy as np\n\n\ndef f(x):\n    return np.log(np.prod(x + 1))\n";
        let alone = check(&["numpy/log-of-product"], product);
        assert!(alone.failures.is_empty() && alone.follow_ups.is_empty());
        let both = check(&["numpy/log-of-product", "numpy/expm1-log1p"], product);
        assert!(both.failures.is_empty());
        let pair = ("numpy/log-of-product", "numpy/expm1-log1p");
        assert_eq!(both.follow_ups.get(&pair), Some(&1));
    }

    #[test]
    fn only_listed_pairs_are_known() {
        let call = "optimize/repeated-call";
        assert_eq!(known("numpy/vecdot", call), Some((ANY_FIX, call)));
        assert_eq!(known("numpy/vecdot", "numpy/vecdot"), None);
        assert_eq!(known("numpy/log-of-product", "numpy/legacy-random"), None);
    }

    #[test]
    fn a_pair_that_no_fix_needs_is_reported() {
        let mut report = Report::default();
        report.seen_follow_ups.extend(listed().skip(1));
        report_unused(&mut report);
        assert_eq!(report.unused_follow_up_failures, 1);
        assert!(report.failures[0].detail.contains("optimize/repeated-call"));
    }
}
