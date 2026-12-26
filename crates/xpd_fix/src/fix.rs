//! The fix of one file.

use std::fmt;

use ruff_diagnostics::{Applicability as RuffApplicability, Edit, Fix, IsolationLevel};
use ruff_text_size::Ranged;
use serde::{Deserialize, Serialize};
use xpd_wire::Applicability;

use crate::deletion::{Consent, Deleted, deleted};
use crate::edit::{overlap, splice};
use crate::imports::{Imports, place};
use crate::source::FileSource;

/// The edits of a fix before [`FileFix::new`] checks them.
#[derive(Debug, Clone)]
pub struct Draft {
    pub level: Applicability,
    pub edits: Vec<Edit>,
    pub imports: Imports,
    pub isolation: IsolationLevel,
}

impl Draft {
    pub fn new(level: Applicability, edits: impl IntoIterator<Item = Edit>) -> Self {
        Self {
            level,
            edits: edits.into_iter().collect(),
            imports: Imports::default(),
            isolation: IsolationLevel::NonOverlapping,
        }
    }

    #[must_use]
    pub fn with_imports(self, imports: Imports) -> Self {
        Self { imports, ..self }
    }

    /// Lets one pass apply only one fix of `group`.
    #[must_use]
    pub fn in_group(self, group: u32) -> Self {
        Self {
            isolation: IsolationLevel::Group(group),
            ..self
        }
    }
}

/// Why a draft is no fix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FixError {
    /// The draft changes nothing.
    Empty,
    /// Two edits write over each other.
    Overlap,
    /// The draft deletes code, which needs a plan that somebody confirms.
    NeedsPlan(Deleted),
    /// The edit at this byte crosses from one notebook cell into the next.
    CrossesCell(usize),
}

impl fmt::Display for FixError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => formatter.write_str("the fix changes nothing"),
            Self::Overlap => formatter.write_str("two edits of the fix write over each other"),
            Self::NeedsPlan(deleted) => write!(
                formatter,
                "the fix deletes {deleted}, which needs a plan answered with `confirm_delete: true`"
            ),
            Self::CrossesCell(at) => write!(
                formatter,
                "the edit at byte {at} crosses from one notebook cell into the next"
            ),
        }
    }
}

impl std::error::Error for FixError {}

/// A set of fixes that was checked together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layer {
    pub id: usize,
    pub len: usize,
}

/// A checked fix of one file. Its edits are applied all together or not at all.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileFix {
    fix: Fix,
    imports: Imports,
    layer: Option<Layer>,
}

fn crosses_cell(source: &FileSource<'_>, edits: &[Edit]) -> Option<usize> {
    let cells = source.cells?;
    let mut crossing = edits
        .iter()
        .filter(|edit| cells.has_cell_boundary(edit.range()));
    Some(crossing.next()?.start().to_usize())
}

impl FileFix {
    /// Checks `draft` against the file `source` that it edits.
    pub fn new(
        source: &FileSource<'_>,
        draft: Draft,
        consent: Consent<'_>,
    ) -> Result<Self, FixError> {
        let Draft {
            level,
            edits,
            imports,
            isolation,
        } = draft;
        let level = match level {
            Applicability::Safe => RuffApplicability::Safe,
            Applicability::Unsafe => RuffApplicability::Unsafe,
        };
        let mut edits = edits.into_iter();
        let first = edits.next().ok_or(FixError::Empty)?;
        let fix = Fix::applicable_edits(first, edits, level).isolate(isolation);
        if overlap(fix.edits()) {
            return Err(FixError::Overlap);
        }
        if let Some(at) = crosses_cell(source, fix.edits()) {
            return Err(FixError::CrossesCell(at));
        }
        if !consent.is_given()
            && let Some(deleted) = deleted(source, fix.edits())
        {
            return Err(FixError::NeedsPlan(deleted));
        }
        Ok(Self {
            fix,
            imports,
            layer: None,
        })
    }

    pub fn level(&self) -> Applicability {
        match self.fix.applicability() {
            RuffApplicability::Safe => Applicability::Safe,
            RuffApplicability::Unsafe | RuffApplicability::DisplayOnly => Applicability::Unsafe,
        }
    }

    pub fn isolation(&self) -> IsolationLevel {
        self.fix.isolation()
    }

    /// The edits in the order of their ranges, without those that add imports.
    pub fn own_edits(&self) -> &[Edit] {
        self.fix.edits()
    }

    pub fn imports(&self) -> &Imports {
        &self.imports
    }

    /// Every edit that this fix makes in `source`, in the order of their ranges.
    pub fn edits(&self, source: &str) -> Vec<Edit> {
        let lines: Vec<&str> = (self.imports.statements.values())
            .map(String::as_str)
            .collect();
        let mut edits = if lines.is_empty() {
            Vec::new()
        } else {
            place(source, self.imports.offset, &lines)
        };
        edits.extend_from_slice(self.fix.edits());
        edits.sort_by_key(|edit| (edit.start(), edit.end()));
        edits
    }

    /// `source` after this fix alone.
    pub fn apply(&self, source: &str) -> String {
        splice(source, &self.edits(source))
    }

    /// The set of fixes that this fix was checked with.
    pub fn layer(&self) -> Option<Layer> {
        self.layer
    }

    pub fn set_layer(&mut self, layer: Layer) {
        self.layer = Some(layer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build::StmtEditor;
    use crate::edit::{delete, insert, replace};
    use crate::plan::tests::confirmed;
    use ruff_notebook::{Notebook, NotebookError};
    use xpd_python::{SynKind, SyntaxView};

    fn check(source: &str, edits: Vec<Edit>, consent: Consent<'_>) -> Result<String, FixError> {
        let view = SyntaxView::parse(source);
        let file = FileSource::python(view.root(source));
        FileFix::new(&file, Draft::new(Applicability::Unsafe, edits), consent)
            .map(|fix| fix.apply(source))
    }

    fn at(source: &str, part: &str) -> std::ops::Range<usize> {
        let start = source.find(part).unwrap();
        start..start + part.len()
    }

    const SOURCE: &str = "import a\n\n\ndef f(x):\n    log(x)\n    return x\n";

    #[test]
    fn an_unsafe_fix_deletes_nothing_without_an_answered_plan() {
        for (part, kind) in [
            ("import a\n", "statement"),
            ("    log(x)\n", "statement"),
            ("def f(x):\n    log(x)\n    return x\n", "definition"),
        ] {
            let edits = vec![delete(at(SOURCE, part))];
            let refused = check(SOURCE, edits.clone(), Consent::None).unwrap_err();
            assert!(matches!(refused, FixError::NeedsPlan(_)), "{refused}");
            assert!(refused.to_string().contains(kind), "{refused}");
            assert_eq!(
                check(SOURCE, edits, Consent::Confirmed(&confirmed())).unwrap(),
                SOURCE.replace(part, "")
            );
        }
    }

    #[test]
    fn a_deletion_cannot_hide_behind_an_empty_statement() {
        for text in ["pass", "...", "# gone\npass", ";"] {
            let edits = vec![replace(at(SOURCE, "log(x)"), text)];
            assert!(
                matches!(
                    check(SOURCE, edits, Consent::None),
                    Err(FixError::NeedsPlan(_))
                ),
                "{text}"
            );
        }
        let removed = {
            let view = SyntaxView::parse(SOURCE);
            let call = (view.root(SOURCE).dfs())
                .find(|node| node.kind() == SynKind::Call)
                .unwrap();
            vec![StmtEditor::around(call).unwrap().remove()]
        };
        assert!(check(SOURCE, removed, Consent::None).is_err());
    }

    #[test]
    fn a_fix_that_moves_a_statement_deletes_nothing() {
        let edits = vec![
            delete(at(SOURCE, "    log(x)\n")),
            replace(at(SOURCE, "return x"), "return log(x)"),
        ];
        assert!(check(SOURCE, edits, Consent::None).is_ok());
        let edits = vec![
            delete(at(SOURCE, "def f(x):\n    log(x)\n    return x\n")),
            insert(0, "b = 1\n"),
        ];
        assert!(check(SOURCE, edits, Consent::None).is_err());
    }

    #[test]
    fn a_part_of_a_statement_can_go() {
        let edits = vec![delete(
            at(SOURCE, "x)\n    return").start..at(SOURCE, "x)\n").end - 2,
        )];
        assert!(check(SOURCE, edits, Consent::None).is_ok());
        assert_eq!(
            check(SOURCE, Vec::new(), Consent::None),
            Err(FixError::Empty)
        );
    }

    #[test]
    fn edits_that_overlap_are_no_fix() {
        let edits = vec![replace(0..6, "a"), replace(3..8, "b")];
        assert_eq!(check(SOURCE, edits, Consent::None), Err(FixError::Overlap));
    }

    #[test]
    fn an_edit_stays_in_its_notebook_cell() -> Result<(), NotebookError> {
        let cell = |source: &str| {
            format!(
                r#"{{"cell_type":"code","execution_count":null,"metadata":{{}},"outputs":[],"source":["{source}"]}}"#
            )
        };
        let notebook = Notebook::from_source_code(&format!(
            r#"{{"cells":[{},{}],"metadata":{{}},"nbformat":4,"nbformat_minor":5}}"#,
            cell("x = 1"),
            cell("y = x")
        ))?;
        let source = notebook.source_code();
        assert_eq!(source, "x = 1\ny = x\n");
        let view = SyntaxView::parse(source);
        let file = FileSource::notebook(view.root(source), notebook.cell_offsets());
        let fix = |edit: Edit| {
            let draft = Draft::new(Applicability::Unsafe, [edit]);
            FileFix::new(
                &file,
                draft,
                Consent::Safe(crate::SafeDeletion::ProjectRule),
            )
        };
        assert_eq!(fix(replace(4..10, "2\nz")), Err(FixError::CrossesCell(4)));
        assert!(fix(replace(4..5, "2")).is_ok());
        assert!(fix(replace(6..7, "z")).is_ok());
        Ok(())
    }
}
