//! What an identifier does where it stands: bind a name, read one, or only label something.

use std::collections::BTreeSet;

use xpd_python::query::{is_bound, is_label, is_parameter_name, python_string_literal};
use xpd_python::{PyNode, SynField, SynKind};

/// Whether `node` is a statement of the module itself.
pub fn top(node: PyNode<'_>) -> bool {
    node.parent()
        .is_some_and(|parent| parent.kind() == SynKind::Module)
}

/// Whether the identifier binds a name, also as the parameter of a function.
pub fn binds(identifier: PyNode<'_>) -> bool {
    is_bound(identifier) || is_parameter_name(identifier)
}

/// Whether the identifier names a member or a keyword instead of a variable: `b` in `a.b`, in
/// `f(b=c)`, in `case a.b` and in `case A(b=c)`.
pub fn label(identifier: PyNode<'_>) -> bool {
    is_label(identifier)
        || identifier
            .parent()
            .is_some_and(|parent| match parent.kind() {
                SynKind::KeywordPattern => parent.child(0) == Some(identifier),
                SynKind::DottedName => is_pattern_member(identifier),
                _ => false,
            })
}

/// Whether the identifier is `b` in `case a.b`.
pub(super) fn is_pattern_member(identifier: PyNode<'_>) -> bool {
    identifier.parent().is_some_and(|parent| {
        parent.kind() == SynKind::DottedName
            && parent.child(0) != Some(identifier)
            && in_case_pattern(parent)
    })
}

/// Whether the identifier is read by a pattern, as `a` in `case a.b` and `case a()`.
pub(super) fn is_pattern_read(identifier: PyNode<'_>) -> bool {
    !is_bound(identifier)
        && identifier.parent().is_some_and(|parent| {
            parent.kind() == SynKind::DottedName
                && parent.child(0) == Some(identifier)
                && in_case_pattern(parent)
        })
}

fn in_case_pattern(node: PyNode<'_>) -> bool {
    node.ancestors()
        .take_while(|around| !matches!(around.kind(), SynKind::Block | SynKind::Module))
        .any(|around| around.kind() == SynKind::CasePattern)
}

/// The import statement that the identifier is part of.
pub(super) fn import_around(identifier: PyNode<'_>) -> Option<PyNode<'_>> {
    identifier
        .ancestors()
        .take_while(|around| around.kind() != SynKind::Block)
        .find(|around| {
            matches!(
                around.kind(),
                SynKind::ImportStatement
                    | SynKind::ImportFromStatement
                    | SynKind::FutureImportStatement
            )
        })
}

/// Whether the identifier is part of an import statement.
pub fn imported_name(identifier: PyNode<'_>) -> bool {
    import_around(identifier).is_some()
}

pub(super) fn is_name(node: PyNode<'_>, name: &str) -> bool {
    node.kind() == SynKind::Identifier && node.text() == name
}

/// Every identifier of the module `root` that is spelled `name`.
pub fn identifiers<'t>(root: PyNode<'t>, name: &str) -> impl Iterator<Item = PyNode<'t>> {
    let nodes = root.source().contains(name).then(|| root.dfs());
    nodes
        .into_iter()
        .flatten()
        .filter(move |node| is_name(*node, name))
}

pub(super) fn is_scope_reader(name: &str) -> bool {
    matches!(name, "eval" | "exec" | "locals" | "globals" | "vars")
}

/// Whether the module `root` has a syntax error, or code that can look a variable up by its text.
pub fn dynamic(root: PyNode<'_>) -> bool {
    root.error_count() > 0
        || root
            .dfs()
            .any(|node| node.kind() == SynKind::Identifier && is_scope_reader(node.text()))
}

/// Whether the module `root` resolves names in ways that a static rewrite cannot follow:
/// [`dynamic`] code, a wildcard import, or `getattr`, `setattr`, `delattr` or `hasattr`.
pub fn reflective(root: PyNode<'_>) -> bool {
    dynamic(root)
        || root.dfs().any(|node| match node.kind() {
            SynKind::WildcardImport => true,
            SynKind::Identifier => {
                matches!(node.text(), "getattr" | "setattr" | "delattr" | "hasattr")
            }
            _ => false,
        })
}

/// The statement around the assignment or definition `node`, when that is at the top of the
/// module.
pub(super) fn top_statement(node: PyNode<'_>) -> Option<PyNode<'_>> {
    let parent = node.parent()?;
    let statement = if matches!(
        parent.kind(),
        SynKind::ExpressionStatement | SynKind::DecoratedDefinition
    ) {
        parent
    } else {
        node
    };
    top(statement).then_some(statement)
}

/// The function or class that the statement `item` defines, under its decorators.
pub(super) fn definition_in(item: PyNode<'_>) -> Option<PyNode<'_>> {
    let definition = if item.kind() == SynKind::DecoratedDefinition {
        item.field(SynField::Definition)?
    } else {
        item
    };
    is_definition(definition).then_some(definition)
}

pub(super) fn is_definition(node: PyNode<'_>) -> bool {
    matches!(
        node.kind(),
        SynKind::FunctionDefinition | SynKind::ClassDefinition
    )
}

/// The strings of the only `__all__ = [...]` of the module `root`. `None` when anything else uses
/// `__all__`, or nothing does.
pub fn literal_exports(root: PyNode<'_>) -> Option<Vec<PyNode<'_>>> {
    let mut uses = identifiers(root, "__all__");
    let (Some(target), None) = (uses.next(), uses.next()) else {
        return None;
    };
    let assignment = target.parent()?;
    if assignment.kind() != SynKind::Assignment
        || !target.is_field(SynField::Left)
        || top_statement(assignment).is_none()
    {
        return None;
    }
    let value = assignment.field(SynField::Right)?;
    if !matches!(value.kind(), SynKind::List | SynKind::Tuple) {
        return None;
    }
    let items: Vec<PyNode<'_>> = value.named_children().collect();
    items
        .iter()
        .all(|item| python_string_literal(*item).is_some())
        .then_some(items)
}

/// The names in the static `__all__` of the module `root`.
pub(super) fn exported_names(root: PyNode<'_>) -> Option<BTreeSet<String>> {
    literal_exports(root)?
        .into_iter()
        .map(python_string_literal)
        .collect()
}

/// Whether the string literal `node` is exactly `text`.
pub(super) fn is_text(node: PyNode<'_>, text: &str) -> bool {
    node.kind() == SynKind::String && python_string_literal(node).as_deref() == Some(text)
}

#[cfg(test)]
mod tests {
    use xpd_python::SyntaxView;

    use super::*;

    fn names(source: &str, test: impl Fn(PyNode<'_>) -> bool) -> Vec<&str> {
        let view = SyntaxView::parse(source);
        view.root(source)
            .dfs()
            .filter(|node| node.kind() == SynKind::Identifier && test(*node))
            .map(|node| &source[node.range()])
            .collect()
    }

    #[test]
    fn a_pattern_reads_labels_and_binds() {
        let source = "match a:\n    case B(c=d) | E.F: ...\n    case {G.H: i, **j}: ...\n";
        assert_eq!(names(source, label), ["c", "F", "H"]);
        assert_eq!(names(source, is_pattern_read), ["B", "E", "G"]);
        assert_eq!(names(source, binds), ["d", "i", "j"]);
        assert_eq!(names("a.b(c=d)\nimport e.f\n", label), ["b", "c"]);
    }

    #[test]
    fn only_code_that_reads_names_by_text_is_dynamic() {
        for (source, is_dynamic, is_reflective) in [
            ("evaluate = 'eval'\n", false, false),
            ("eval(x)\n", true, true),
            ("def f(:\n", true, true),
            ("getattr(a, b)\n", false, true),
            ("from a import *\n", false, true),
            ("a = b * c\n", false, false),
        ] {
            let view = SyntaxView::parse(source);
            let root = view.root(source);
            assert_eq!(dynamic(root), is_dynamic, "{source}");
            assert_eq!(reflective(root), is_reflective, "{source}");
        }
    }

    #[test]
    fn exports_need_one_plain_top_level_list() {
        for (source, found) in [
            ("__all__ = ['a', \"b\"]\n", Some(vec!["a", "b"])),
            ("__all__ = ('a',)\n", Some(vec!["a"])),
            ("__all__ = ['a']\n__all__ += ['b']\n", None),
            ("__all__ = ['a', b]\n", None),
            ("if x:\n    __all__ = ['a']\n", None),
            ("a = 1\n", None),
        ] {
            let view = SyntaxView::parse(source);
            let expected = found.map(|names| names.into_iter().map(str::to_owned).collect());
            assert_eq!(exported_names(view.root(source)), expected, "{source}");
        }
    }
}
