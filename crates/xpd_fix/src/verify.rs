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

    /// `text` after the fixes of `rule`, or `None` when they leave it as it is.
    fn refix(&self, path: &Path, text: &str, rule: &str) -> Option<String>;
}

/// Why a fix is wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rejection {
    /// The new text does not parse.
    Syntax { path: PathBuf, error: String },
    /// The diagnostic that the fix is for is still there.
    NotCleared { path: PathBuf, rule: String },
    /// The file has more findings of `rule` than before.
    Introduced { path: PathBuf, rule: String },
    /// The same fix changes the text again.
    NotIdempotent { path: PathBuf, rule: String },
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
            Self::NotIdempotent { path, rule } => {
                write!(formatter, "{rule} fixes {} again", path.display())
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

    /// Checks the fix of `origin`, which turns each `before` into its `after`. The first file is
    /// the one that holds `origin`. A file without an `after` is deleted, so nothing in it counts.
    ///
    /// A new finding rejects the fix when it is at least as severe as `origin`.
    pub fn verify(
        &self,
        origin: &Finding,
        files: &[(&Path, &str, Option<&str>)],
    ) -> Result<(), Rejection> {
        for (index, &(path, before, after)) in files.iter().enumerate() {
            let Some(after) = after else { continue };
            check_syntax(path, before, after)?;
            let now = self.recheck.findings(path, after);
            if index == 0 {
                let place = moved(&origin.range, before, after);
                let stays = now
                    .iter()
                    .any(|finding| finding.rule == origin.rule && finding.range == place);
                if stays {
                    return Err(Rejection::NotCleared {
                        path: path.to_owned(),
                        rule: origin.rule.clone(),
                    });
                }
            }
            let mut counts: BTreeMap<&str, isize> = BTreeMap::new();
            let earlier = self.recheck.findings(path, before);
            for finding in &earlier {
                *counts.entry(&finding.rule).or_default() -= 1;
            }
            for finding in &now {
                let count = counts.entry(&finding.rule).or_default();
                *count += 1;
                if *count > 0 && finding.severity >= origin.severity {
                    return Err(Rejection::Introduced {
                        path: path.to_owned(),
                        rule: finding.rule.clone(),
                    });
                }
            }
            if self.recheck.refix(path, after, &origin.rule).is_some() {
                return Err(Rejection::NotIdempotent {
                    path: path.to_owned(),
                    rule: origin.rule.clone(),
                });
            }
        }
        Ok(())
    }
}

/// A Python file must parse after a fix. One that did not parse before may stay that way.
fn check_syntax(path: &Path, before: &str, after: &str) -> Result<(), Rejection> {
    let is_python = path.extension().is_some_and(|extension| {
        ["py", "pyi", "ipynb"]
            .iter()
            .any(|known| extension == *known)
    });
    if !is_python || parses_python_cells(after) || !parses_python_cells(before) {
        return Ok(());
    }
    let error = parse_python(after).err().unwrap_or_default();
    Err(Rejection::Syntax {
        path: path.to_owned(),
        error,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reports each `bad`, each `worse` and each `note`, and can turn `loop` into `loop loop`.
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

        fn refix(&self, _: &Path, text: &str, _: &str) -> Option<String> {
            text.contains("loop")
                .then(|| text.replace("loop", "loop loop"))
        }
    }

    fn verify(before: &str, after: &str) -> Result<(), Rejection> {
        let origin = (Words.findings(Path::new("a.py"), before))
            .into_iter()
            .find(|finding| finding.rule == "bad")
            .unwrap();
        let file = (Path::new("a.py"), before, Some(after));
        Verifier::new(&Words).verify(&origin, &[file])
    }

    #[test]
    fn a_fix_that_clears_its_finding_passes() {
        assert_eq!(verify("x = bad\n", "x = good\n"), Ok(()));
        assert_eq!(verify("x = bad, bad\n", "x = good, bad\n"), Ok(()));
        assert_eq!(verify("x = bad\n", "x = note\n"), Ok(()));
        assert_eq!(verify("%ls\nx = bad\n", "%ls\nx = good\n"), Ok(()));
        assert_eq!(verify("x = = bad\n", "x = = good\n"), Ok(()));
    }

    #[test]
    fn each_kind_of_wrong_fix_is_rejected() {
        let path = || PathBuf::from("a.py");
        assert!(matches!(
            verify("x = bad\n", "x = = good\n"),
            Err(Rejection::Syntax { .. })
        ));
        assert_eq!(
            verify("x = bad\n", "y = 1\nx = bad\n"),
            Err(Rejection::NotCleared {
                path: path(),
                rule: "bad".to_owned()
            })
        );
        for rule in ["bad", "worse"] {
            assert_eq!(
                verify("x = bad, 1\n", &format!("x = 12, {rule}, {rule}\n")),
                Err(Rejection::Introduced {
                    path: path(),
                    rule: rule.to_owned()
                })
            );
        }
        assert_eq!(
            verify("x = bad\n", "x = loop\n"),
            Err(Rejection::NotIdempotent {
                path: path(),
                rule: "bad".to_owned()
            })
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
            verify(&files),
            Err(Rejection::Introduced { path, .. }) if path == Path::new("b.py")
        ));
        files[1].2 = None;
        assert_eq!(verify(&files), Ok(()));
    }
}
