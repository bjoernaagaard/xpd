//! Checks of a fix on the texts that it makes, before anything is written.

use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;
use std::path::{Path, PathBuf};

use xpd_python::{parse_python, parses_python_cells};
use xpd_wire::Severity;

use crate::edit::{difference, range_of};

/// A diagnostic in one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub rule: String,
    pub severity: Severity,
    pub range: Range<usize>,
}

/// What can lint a file that is not on disk. The crates that check files implement this, so that
/// a fix can be checked without a dependency on them.
pub trait Recheck {
    /// The findings in the file `path` with the content `text`. A checker of whole projects also
    /// returns the findings that this text causes in the file through other files.
    fn findings(&self, path: &Path, text: &str) -> Vec<Finding>;
}

/// Why a fix is wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rejection {
    /// The new text does not parse.
    Syntax { path: PathBuf, error: String },
    /// The diagnostic that the fix is for is still there, or another one of its rule replaced it.
    /// The fix can then apply again without an end.
    NotCleared { path: PathBuf, rule: String },
    /// The file has more findings of `rule` than before.
    Introduced { path: PathBuf, rule: String },
}

impl fmt::Display for Rejection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax { path, error } => {
                write!(formatter, "{} no longer parses: {error}", path.display())
            }
            Self::NotCleared { path, rule } => {
                write!(formatter, "{} still has {rule}", path.display())
            }
            Self::Introduced { path, rule } => {
                write!(formatter, "{} has a new {rule}", path.display())
            }
        }
    }
}

/// Where the code at `old` in `before` is in `after`, which differ in one stretch.
fn moved(old: &Range<usize>, before: &str, after: &str) -> Range<usize> {
    let change = range_of(&difference(before, after));
    let map = |at: usize| {
        if at <= change.start {
            at
        } else if at >= change.end {
            at + after.len() - before.len()
        } else {
            change.start
        }
    };
    let start = map(old.start);
    start..map(old.end).max(start)
}

/// Checks fixes with a [`Recheck`].
pub struct Verifier<'r> {
    recheck: &'r dyn Recheck,
}

impl<'r> Verifier<'r> {
    pub fn new(recheck: &'r dyn Recheck) -> Self {
        Self { recheck }
    }

    /// What is wrong with the fix of `origin`, which turns each `before` into its `after`. The first
    /// file is the one that holds `origin`. A file without an `after` is deleted, so nothing in it
    /// counts.
    ///
    /// A new finding rejects the fix when it is at least as severe as `origin`. A fix that passes
    /// leaves fewer findings of its own rule, so it cannot apply again and again.
    pub fn verify(
        &self,
        origin: &Finding,
        files: &[(&Path, &str, Option<&str>)],
    ) -> Vec<Rejection> {
        let mut rejections = Vec::new();
        for (index, &(path, before, after)) in files.iter().enumerate() {
            let Some(after) = after else { continue };
            if let Some(rejection) = check_syntax(path, before, after) {
                rejections.push(rejection);
                continue;
            }
            let earlier = self.recheck.findings(path, before);
            let now = self.recheck.findings(path, after);
            let mut counts: BTreeMap<&str, (isize, Severity)> = BTreeMap::new();
            for finding in &earlier {
                let entry = counts.entry(&finding.rule).or_insert((0, Severity::Off));
                entry.0 -= 1;
            }
            for finding in &now {
                let entry = counts.entry(&finding.rule).or_insert((0, Severity::Off));
                entry.0 += 1;
                entry.1 = entry.1.max(finding.severity);
            }
            let own = counts.get(origin.rule.as_str()).map_or(0, |count| count.0);
            if index == 0 && own <= 0 && (own == 0 || stays(origin, &earlier, &now, before, after))
            {
                rejections.push(Rejection::NotCleared {
                    path: path.to_owned(),
                    rule: origin.rule.clone(),
                });
            }
            let introduced = (counts.iter())
                .filter(|(_, (more, severity))| *more > 0 && *severity >= origin.severity);
            rejections.extend(introduced.map(|(rule, _)| Rejection::Introduced {
                path: path.to_owned(),
                rule: (*rule).to_owned(),
            }));
        }
        rejections
    }
}

/// Whether `origin` is among the findings `now`. When the fix removes one of two equal lines, the
/// texts do not show which one, so a finding with the same text that is gone counts as `origin`.
fn stays(
    origin: &Finding,
    earlier: &[Finding],
    now: &[Finding],
    before: &str,
    after: &str,
) -> bool {
    let still = |finding: &Finding| {
        let place = moved(&finding.range, before, after);
        (now.iter()).any(|other| other.rule == origin.rule && other.range == place)
    };
    let twin_is_gone = || {
        earlier.iter().any(|other| {
            other.rule == origin.rule
                && other.range != origin.range
                && before[other.range.clone()] == before[origin.range.clone()]
                && !still(other)
        })
    };
    still(origin) && !twin_is_gone()
}

/// A Python file must parse after a fix. One that did not parse before may stay that way.
fn check_syntax(path: &Path, before: &str, after: &str) -> Option<Rejection> {
    let is_python = path.extension().is_some_and(|extension| {
        ["py", "pyi", "ipynb"]
            .iter()
            .any(|known| extension == *known)
    });
    if !is_python || parses_python_cells(after) || !parses_python_cells(before) {
        return None;
    }
    let error = parse_python(after).err().unwrap_or_default();
    Some(Rejection::Syntax {
        path: path.to_owned(),
        error,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reports each `bad`, each `worse` and each `note`.
    struct Words;

    impl Recheck for Words {
        fn findings(&self, _: &Path, text: &str) -> Vec<Finding> {
            let rules = [
                ("bad", Severity::Warning),
                ("worse", Severity::Error),
                ("note", Severity::Hint),
            ];
            (rules.iter())
                .flat_map(|(rule, severity)| {
                    text.match_indices(rule).map(|(at, _)| Finding {
                        rule: (*rule).to_owned(),
                        severity: *severity,
                        range: at..at + rule.len(),
                    })
                })
                .collect()
        }
    }

    fn verify(before: &str, after: &str) -> Vec<Rejection> {
        let origin = (Words.findings(Path::new("a.py"), before))
            .into_iter()
            .find(|finding| finding.rule == "bad")
            .unwrap();
        let file = (Path::new("a.py"), before, Some(after));
        Verifier::new(&Words).verify(&origin, &[file])
    }

    #[test]
    fn a_fix_that_clears_its_finding_passes() {
        for (before, after) in [
            ("x = bad\n", "x = good\n"),
            ("x = bad, bad\n", "x = good, bad\n"),
            ("x = bad\n", "x = note\n"),
            ("%ls\nx = bad\n", "%ls\nx = good\n"),
            ("x = = bad\n", "x = = good\n"),
            ("x = bad\nx = bad\n", "x = bad\n"),
        ] {
            assert_eq!(verify(before, after), [], "{before:?} -> {after:?}");
        }
    }

    #[test]
    fn each_kind_of_wrong_fix_is_rejected() {
        let path = || PathBuf::from("a.py");
        let not_cleared = || Rejection::NotCleared {
            path: path(),
            rule: "bad".to_owned(),
        };
        let introduced = |rule: &str| Rejection::Introduced {
            path: path(),
            rule: rule.to_owned(),
        };
        assert!(matches!(
            verify("x = bad\n", "x = = good\n")[..],
            [Rejection::Syntax { .. }]
        ));
        for (before, after) in [
            ("x = bad\n", "y = 1\nx = bad\n"),
            ("x = bad, 1\n", "x = 1, bad\n"),
        ] {
            assert_eq!(
                verify(before, after),
                [not_cleared()],
                "{before:?} -> {after:?}"
            );
        }
        assert_eq!(
            verify("x = bad\n", "x = 12, bad, bad\n"),
            [introduced("bad")]
        );
        assert_eq!(
            verify("x = bad\n", "x = worse, bad\n"),
            [not_cleared(), introduced("worse")]
        );
    }

    #[test]
    fn every_file_of_a_fix_counts() {
        let origin = &Words.findings(Path::new("a.py"), "bad\n")[0];
        let mut files = vec![
            (Path::new("a.py"), "bad\n", Some("good\n")),
            (Path::new("b.py"), "x\n", Some("worse\n")),
        ];
        let verify = |files: &[_]| Verifier::new(&Words).verify(origin, files);
        assert!(matches!(
            &verify(&files)[..],
            [Rejection::Introduced { path, .. }] if path == Path::new("b.py")
        ));
        files[1].2 = None;
        assert_eq!(verify(&files), []);
    }
}
