//! Shared AST helpers for skipping Python docstrings during syntax comparisons.

use crate::syntax::Node;

/// Whether `node` is a docstring: the first named statement of a module, class or function body
/// holding only a string literal.
pub(crate) fn is_docstring(node: &Node<'_>) -> bool {
    if node.kind() != "expression_statement" {
        return false;
    }
    let mut named = node.children().filter(Node::is_named);
    if named.next().is_none_or(|child| child.kind() != "string") || named.next().is_some() {
        return false;
    }
    let Some(parent) = node.parent() else {
        return false;
    };
    if !matches!(parent.kind().as_ref(), "block" | "module") {
        return false;
    }
    parent
        .children()
        .find(|child| child.is_named() && !child.kind().contains("comment"))
        .is_some_and(|first| first.range() == node.range())
}
