//! The Python half of the `untangle` rules: what one file gives each workspace analysis, and the
//! edits that fix what the analyses report.
//!
//! Everything here reads [`PyNode`]s and does no parsing of its own files, so that a caller can
//! share one [`SyntaxView`](xpd_python::SyntaxView) between the analyzers. A fixer returns
//! [`TextEdit`]s and never checks that the result parses. Its caller does that for all edits of a
//! file together.

pub mod default_args;
pub mod fixes;
pub mod inline_expressions;
pub mod inline_helpers;
pub mod reexport;
pub mod validators;

use std::ops::Range;
use std::path::Path;

use xpd_fix::Edit;
use xpd_fix::edit::{line_start, range_of, text_of};
use xpd_python::query::python_string_literal;
use xpd_python::{PyNode, SynField, SynKind};

/// Bytes of a file and the text that replaces them.
pub type TextEdit = (Range<usize>, String);

/// The file that makes a folder a package.
const INIT: &str = "__init__.py";

fn text_edit(edit: &Edit) -> TextEdit {
    (range_of(edit), text_of(edit).to_owned())
}

/// The bytes of `line`, counted from 1, with its line ending.
fn line_range(source: &str, line: usize) -> Option<Range<usize>> {
    let start = match line.checked_sub(2) {
        Some(newlines) => source.match_indices('\n').nth(newlines)?.0 + 1,
        None => 0,
    };
    let end = source[start..]
        .find('\n')
        .map_or(source.len(), |newline| start + newline + 1);
    (line > 0 && start < end).then_some(start..end)
}

/// The nodes that start on `line`, each before its children.
fn nodes_on_line(root: PyNode<'_>, line: usize) -> impl Iterator<Item = PyNode<'_>> {
    let span = line_range(root.source(), line).unwrap_or_default();
    let nodes: Vec<PyNode<'_>> = root.within(&span).collect();
    nodes.into_iter()
}

/// Whether only spaces come before `node` on its line.
fn starts_line(node: PyNode<'_>) -> bool {
    let start = node.range().start;
    let source = node.source();
    source[line_start(source, start)..start].trim().is_empty()
}

/// What follows `node` on its last line.
fn rest_of_line(node: PyNode<'_>) -> &str {
    let rest = &node.source()[node.range().end..];
    rest.split('\n').next().unwrap_or_default().trim()
}

/// Whether no other code shares the lines of `node`.
fn owns_lines(node: PyNode<'_>) -> bool {
    let rest = rest_of_line(node);
    starts_line(node) && (rest.is_empty() || rest.starts_with('#'))
}

/// The strings of the only `__all__ = [...]` of a module. `None` when anything else uses
/// `__all__`.
fn literal_exports(root: PyNode<'_>) -> Option<Vec<String>> {
    let mut uses =
        (root.dfs()).filter(|node| node.kind() == SynKind::Identifier && node.text() == "__all__");
    let target = uses.next()?;
    let assignment = target.parent()?;
    let is_only_assignment = uses.next().is_none()
        && assignment.kind() == SynKind::Assignment
        && target.is_field(SynField::Left)
        && (assignment.parent().and_then(PyNode::parent))
            .is_some_and(|around| around.kind() == SynKind::Module);
    let value = assignment.field(SynField::Right)?;
    if !is_only_assignment || !matches!(value.kind(), SynKind::List | SynKind::Tuple) {
        return None;
    }
    value.named_children().map(python_string_literal).collect()
}

/// The dotted name of the module at `path`, from the folder that holds its outermost package. A
/// file in no package is a script, and Python starts from the script's own folder.
fn module_name(path: &Path) -> Option<String> {
    let mut top = path.parent().unwrap_or(Path::new(""));
    while top.join(INIT).is_file()
        && let Some(above) = top.parent()
    {
        top = above;
    }
    let mut parts: Vec<&str> = (path.strip_prefix(top).ok()?.iter())
        .filter_map(|part| part.to_str())
        .collect();
    let last = parts.pop()?;
    if last != INIT {
        parts.push(Path::new(last).file_stem()?.to_str()?);
    }
    (!parts.is_empty()).then(|| parts.join("."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use xpd_python::SyntaxView;

    /// Runs `ask` on the module node of `source`.
    pub(super) fn on<T>(source: &str, ask: impl FnOnce(PyNode<'_>) -> T) -> T {
        let view = SyntaxView::parse(source);
        ask(view.root(source))
    }

    /// `source` with the edits that `fix` asks for, which must leave valid Python.
    pub(super) fn fixed(
        source: &str,
        fix: impl FnOnce(PyNode<'_>) -> Option<Vec<TextEdit>>,
    ) -> Option<String> {
        let edits = on(source, fix)?;
        let edits: Vec<Edit> = (edits.into_iter())
            .map(|(range, text)| xpd_fix::edit::replace(range, text))
            .collect();
        let after = xpd_fix::edit::splice(source, &edits);
        assert!(xpd_python::parses_python(&after), "{after}");
        Some(after)
    }

    #[test]
    fn a_line_is_found_by_its_number() {
        for (line, range) in [
            (0, None),
            (1, Some(0..2)),
            (2, Some(2..3)),
            (3, Some(3..4)),
            (4, None),
        ] {
            assert_eq!(line_range("a\n\nb", line), range, "{line}");
        }
        assert_eq!(line_range("a\n", 2), None);
        assert_eq!(line_range("", 1), None);
    }

    #[test]
    fn only_one_plain_dunder_all_is_literal() {
        for (source, names) in [
            ("__all__ = ['a', \"b\"]\n", Some(vec!["a", "b"])),
            ("__all__ = ['a']\n__all__ += ['b']\n", None),
            ("__all__ = ['a', b]\n", None),
            ("if x:\n    __all__ = ['a']\n", None),
            ("a = 1\n", None),
        ] {
            let names = names.map(|names| names.into_iter().map(str::to_owned).collect());
            assert_eq!(on(source, literal_exports), names, "{source}");
        }
    }
}
