//! The gate that keeps a fix from deleting code that nobody agreed to delete.

use std::fmt;
use std::ops::Range;

use ruff_diagnostics::Edit;
use xpd_python::{PyNode, SynKind};

use crate::edit::{range_of, text_of};
use crate::plan::Confirm;
use crate::source::FileSource;

/// Why a fix may delete code without asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SafeDeletion {
    /// The statement does nothing with the library version that the rule is for: an import from
    /// `library.__future__`, or an option that is always on.
    NoEffect,
    /// Another import in the file binds the same names.
    RepeatedImport,
    /// The comment suppresses nothing.
    UnusedSuppression,
    /// The line only keeps a test from running.
    TestMarker,
    /// The code moves to the place that used it, or that place now uses what it stood for.
    Inlined,
    /// A rule of the user's own project asks for the deletion.
    ProjectRule,
}

/// What allows a fix to delete code.
#[derive(Debug, Clone, Copy, Default)]
pub enum Consent<'a> {
    #[default]
    None,
    Safe(SafeDeletion),
    /// Somebody answered a plan with `confirm_delete: true`.
    Confirmed(&'a Confirm),
}

impl Consent<'_> {
    pub(crate) fn is_given(self) -> bool {
        !matches!(self, Self::None)
    }
}

/// Code that a fix deletes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Deleted {
    Statement(Range<usize>),
    /// A function or a class.
    Definition(Range<usize>),
    File,
}

impl fmt::Display for Deleted {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Statement(range) => write!(formatter, "the statement at bytes {range:?}"),
            Self::Definition(range) => write!(formatter, "the definition at bytes {range:?}"),
            Self::File => formatter.write_str("the file"),
        }
    }
}

/// Whether `text` holds no code: only blank lines, comments, `pass` and `...`.
fn is_empty_code(text: &str) -> bool {
    text.lines().all(|line| {
        let code = line.split('#').next().unwrap_or_default();
        code.split(';')
            .all(|part| matches!(part.trim(), "" | "pass" | "..."))
    })
}

fn is_statement(kind: SynKind) -> bool {
    matches!(
        kind,
        SynKind::AssertStatement
            | SynKind::BreakStatement
            | SynKind::ContinueStatement
            | SynKind::DeleteStatement
            | SynKind::ExecStatement
            | SynKind::ExpressionStatement
            | SynKind::ForStatement
            | SynKind::FutureImportStatement
            | SynKind::GlobalStatement
            | SynKind::IfStatement
            | SynKind::ImportFromStatement
            | SynKind::ImportStatement
            | SynKind::MatchStatement
            | SynKind::NonlocalStatement
            | SynKind::PrintStatement
            | SynKind::RaiseStatement
            | SynKind::ReturnStatement
            | SynKind::TryStatement
            | SynKind::TypeAliasStatement
            | SynKind::WhileStatement
            | SynKind::WithStatement
    )
}

fn is_definition(kind: SynKind) -> bool {
    matches!(
        kind,
        SynKind::ClassDefinition | SynKind::DecoratedDefinition | SynKind::FunctionDefinition
    )
}

/// The first statement or definition in `range`, and a definition before any statement.
fn first_unit(root: PyNode<'_>, range: &Range<usize>) -> Option<Deleted> {
    let inside = |node: &PyNode<'_>| {
        let node = node.range();
        range.start <= node.start && node.end <= range.end && !node.is_empty()
    };
    let mut statement = None;
    for node in root.within(range).filter(inside) {
        if is_definition(node.kind()) {
            return Some(Deleted::Definition(node.range()));
        }
        if statement.is_none() && is_statement(node.kind()) && !is_empty_code(node.text()) {
            statement = Some(Deleted::Statement(node.range()));
        }
    }
    statement
}

fn first_line(text: &str, range: &Range<usize>) -> Option<Deleted> {
    let starts_line = text[..range.start]
        .rsplit('\n')
        .next()
        .is_some_and(|before| before.trim().is_empty());
    let ends_line = text[range.end..]
        .split('\n')
        .next()
        .is_some_and(|after| after.trim().is_empty());
    let deleted = text[range.clone()].trim();
    (starts_line && ends_line && !deleted.is_empty()).then(|| Deleted::Statement(range.clone()))
}

/// The code that `edits` delete and do not write again. `None` when they delete none.
///
/// An edit deletes code when it covers a whole statement and writes nothing in its place. The
/// statement still counts as rewritten when another edit of the same fix writes code, because
/// that is what a fix that moves or inlines a value looks like. A function or a class always
/// counts as deleted.
pub(crate) fn deleted(source: &FileSource<'_>, edits: &[Edit]) -> Option<Deleted> {
    let mut statement = None;
    let mut writes = false;
    for edit in edits {
        if !is_empty_code(text_of(edit)) {
            writes = true;
            continue;
        }
        let range = range_of(edit);
        if range.is_empty() {
            continue;
        }
        let unit = match source.root {
            Some(root) => first_unit(root, &range),
            None => first_line(source.text, &range),
        };
        match unit {
            Some(Deleted::Statement(_)) => statement = statement.or(unit),
            Some(_) => return unit,
            None => {}
        }
    }
    statement.filter(|_| !writes)
}
