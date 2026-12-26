//! Where in a scope a rewrite may add or move code.

use xpd_python::{PyNode, SynField, SynKind};

/// The function or class around `node`.
pub fn enclosing_definition(node: PyNode<'_>) -> Option<PyNode<'_>> {
    node.ancestors().find(|around| {
        matches!(
            around.kind(),
            SynKind::FunctionDefinition | SynKind::ClassDefinition
        )
    })
}

/// The function, class or module around `node`.
pub fn enclosing_scope(node: PyNode<'_>) -> PyNode<'_> {
    enclosing_definition(node).unwrap_or_else(|| node.root())
}

/// Whether a function or a class stands between `node` and `scope`.
pub fn in_nested_definition(node: PyNode<'_>, scope: PyNode<'_>) -> bool {
    node.ancestors()
        .take_while(|around| *around != scope)
        .any(|around| {
            matches!(
                around.kind(),
                SynKind::FunctionDefinition | SynKind::ClassDefinition
            )
        })
}

/// Whether a comprehension stands between `node` and `outer`. Code in one runs once for each item.
pub fn in_comprehension(node: PyNode<'_>, outer: PyNode<'_>) -> bool {
    node.ancestors()
        .take_while(|around| *around != outer)
        .any(|around| {
            matches!(
                around.kind(),
                SynKind::ListComprehension
                    | SynKind::DictionaryComprehension
                    | SynKind::SetComprehension
                    | SynKind::GeneratorExpression
            )
        })
}

/// The spaces before `node`. `None` when it does not start its line.
pub fn indent_of(node: PyNode<'_>) -> Option<&str> {
    let indent = node.source()[..node.range().start].rsplit('\n').next()?;
    indent.bytes().all(|byte| byte == b' ').then_some(indent)
}

/// The first statement of a function or class that is not its docstring.
pub fn first_statement(definition: PyNode<'_>) -> Option<PyNode<'_>> {
    let mut statements = (definition.field(SynField::Body)?.named_children())
        .filter(|node| node.kind() != SynKind::Comment);
    let first = statements.next()?;
    let is_text = first.kind() == SynKind::ExpressionStatement
        && first.named_children().next().is_some_and(|value| {
            matches!(value.kind(), SynKind::String | SynKind::ConcatenatedString)
        });
    if is_text {
        statements.next()
    } else {
        Some(first)
    }
}

/// Whether a rewrite may add a name to `scope`. Code that reads its own names by their text, as
/// `locals()` and `eval` do, would see the new one. Python also normalizes names that are not
/// ASCII, so two of them can be equal although their text is not.
pub fn accepts_new_names(scope: PyNode<'_>) -> bool {
    let is_name = |node: &PyNode<'_>| node.kind() == SynKind::Identifier;
    let source = scope.source();
    let foreign = !source.is_ascii()
        && (scope.root().dfs())
            .filter(is_name)
            .any(|name| !name.text().is_ascii());
    !foreign
        && !scope.dfs().filter(is_name).any(|name| {
            matches!(
                name.text(),
                "locals" | "vars" | "exec" | "eval" | "_getframe" | "currentframe"
            )
        })
}
