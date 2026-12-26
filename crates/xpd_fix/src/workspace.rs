//! The fix of several files.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ruff_diagnostics::{Edit, IsolationLevel};
use xpd_wire::Applicability;

use crate::deletion::{Consent, Deleted};
use crate::fix::{Draft, FileFix, FixError};
use crate::imports::Imports;
use crate::plan::FixPlan;
use crate::source::FileSource;

/// What a fixer returns for a finding.
#[derive(Debug, Clone)]
pub enum Remedy {
    /// A fix that needs no more input.
    Fix(WorkspaceFix),
    /// Questions that somebody has to answer first.
    Plan(FixPlan),
}

impl From<WorkspaceFix> for Remedy {
    fn from(fix: WorkspaceFix) -> Self {
        Self::Fix(fix)
    }
}

impl From<FixPlan> for Remedy {
    fn from(plan: FixPlan) -> Self {
        Self::Plan(plan)
    }
}

/// A change to one file before [`WorkspaceFix::new`] checks it. Paths are relative to the root of
/// the workspace.
#[derive(Clone)]
pub enum Change<'a> {
    Edit {
        path: PathBuf,
        source: FileSource<'a>,
        edits: Vec<Edit>,
        imports: Imports,
    },
    Create {
        path: PathBuf,
        text: String,
    },
    /// Needs a [`Consent`].
    Delete {
        path: PathBuf,
    },
    Rename {
        from: PathBuf,
        to: PathBuf,
    },
}

/// A checked change to one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileChange {
    Edit(FileFix),
    Create(String),
    Delete,
    /// The file moves here, with the edits of the fix applied.
    Rename(PathBuf, Option<FileFix>),
}

/// A checked fix. Every file changes, or none does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceFix {
    level: Applicability,
    files: BTreeMap<PathBuf, FileChange>,
}

impl WorkspaceFix {
    /// Checks `changes` as one fix. Each file may have one edit and one rename.
    pub fn new<'a>(
        level: Applicability,
        changes: impl IntoIterator<Item = Change<'a>>,
        consent: Consent<'_>,
    ) -> Result<Self, FixError> {
        let mut files: BTreeMap<PathBuf, FileChange> = BTreeMap::new();
        for change in changes {
            let (path, change) = match change {
                Change::Edit {
                    path,
                    source,
                    edits,
                    imports,
                } => {
                    let draft = Draft {
                        level,
                        edits,
                        imports,
                        isolation: IsolationLevel::NonOverlapping,
                    };
                    let fix = FileFix::new(&source, draft, consent)?;
                    (path, FileChange::Edit(fix))
                }
                Change::Create { path, text } => (path, FileChange::Create(text)),
                Change::Delete { .. } if !consent.is_given() => {
                    return Err(FixError::NeedsPlan(Deleted::File));
                }
                Change::Delete { path } => (path, FileChange::Delete),
                Change::Rename { from, to } => (from, FileChange::Rename(to, None)),
            };
            let change = match (files.remove(&path), change) {
                (None, change) => change,
                (Some(FileChange::Edit(fix)), FileChange::Rename(to, None))
                | (Some(FileChange::Rename(to, None)), FileChange::Edit(fix)) => {
                    FileChange::Rename(to, Some(fix))
                }
                (Some(_), _) => return Err(FixError::Overlap),
            };
            files.insert(path, change);
        }
        if files.is_empty() {
            return Err(FixError::Empty);
        }
        Ok(Self { level, files })
    }

    /// The fix of the one file `path`.
    pub fn of_file(path: PathBuf, fix: FileFix) -> Self {
        Self {
            level: fix.level(),
            files: BTreeMap::from([(path, FileChange::Edit(fix))]),
        }
    }

    pub fn level(&self) -> Applicability {
        self.level
    }

    pub fn files(&self) -> impl Iterator<Item = (&Path, &FileChange)> {
        (self.files.iter()).map(|(path, change)| (path.as_path(), change))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::{delete, replace};
    use crate::plan::tests::confirmed;
    use xpd_python::SyntaxView;

    #[test]
    fn a_file_goes_only_with_an_answered_plan() {
        let gone = || {
            [Change::Delete {
                path: "a.py".into(),
            }]
        };
        for level in [Applicability::Safe, Applicability::Unsafe] {
            assert_eq!(
                WorkspaceFix::new(level, gone(), Consent::None),
                Err(FixError::NeedsPlan(Deleted::File))
            );
        }
        let confirm = confirmed();
        let fix = WorkspaceFix::new(Applicability::Unsafe, gone(), Consent::Confirmed(&confirm));
        assert!(fix.is_ok());
    }

    #[test]
    fn one_bad_edit_refuses_the_whole_fix() {
        let source = "import a\nb = a\n";
        let view = SyntaxView::parse(source);
        let edit = |path: &str, edit: Edit| Change::Edit {
            path: path.into(),
            source: FileSource::python(view.root(source)),
            edits: vec![edit],
            imports: Imports::default(),
        };
        let good = || edit("a.py", replace(9..10, "c"));
        let new = |changes: Vec<Change<'_>>| {
            WorkspaceFix::new(Applicability::Unsafe, changes, Consent::None)
        };
        assert!(new(vec![good()]).is_ok());
        assert!(matches!(
            new(vec![good(), edit("b.py", delete(0..9))]),
            Err(FixError::NeedsPlan(_))
        ));
        assert_eq!(new(vec![good(), good()]), Err(FixError::Overlap));
        assert_eq!(new(Vec::new()), Err(FixError::Empty));
    }

    #[test]
    fn a_file_can_move_and_change() {
        let source = "b = 1\n";
        let view = SyntaxView::parse(source);
        let changes = [
            Change::Rename {
                from: "a.py".into(),
                to: "b.py".into(),
            },
            Change::Edit {
                path: "a.py".into(),
                source: FileSource::python(view.root(source)),
                edits: vec![replace(4..5, "2")],
                imports: Imports::default(),
            },
        ];
        let fix = WorkspaceFix::new(Applicability::Unsafe, changes, Consent::None).unwrap();
        let (path, change) = fix.files().next().unwrap();
        assert_eq!(path, Path::new("a.py"));
        assert!(matches!(change, FileChange::Rename(to, Some(_)) if to == Path::new("b.py")));
    }
}
