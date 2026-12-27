//! Scope lookup, fresh identifier generation, and source range splicing for Python rewriters.

use crate::names::FileIndex;
use crate::syntax::Node;
pub(super) fn fresh_name(index: &FileIndex<'_>, base: &str) -> String {
    let mut name = base.to_owned();
    let mut suffix = 1;
    while !index.occurrences(&name).is_empty() {
        suffix += 1;
        name = format!("{base}_{suffix}");
    }
    name
}

pub(super) fn replace_ranges(
    source: &str,
    range: std::ops::Range<usize>,
    edits: &[(std::ops::Range<usize>, String)],
) -> String {
    let mut text = source[range.clone()].to_owned();
    for (part, replacement) in edits.iter().rev() {
        text.replace_range(
            part.start - range.start..part.end - range.start,
            replacement,
        );
    }
    text
}

pub(super) fn indent_of<'s>(source: &'s str, node: &Node<'_>) -> Option<&'s str> {
    let indent = source[..node.range().start].rsplit('\n').next()?;
    indent.bytes().all(|byte| byte == b' ').then_some(indent)
}

pub(crate) fn enclosing_def_or_class<'t>(node: &Node<'t>) -> Option<Node<'t>> {
    node.ancestors().find(|ancestor| {
        matches!(
            ancestor.kind().as_ref(),
            "function_definition" | "class_definition"
        )
    })
}

pub(super) fn body_insertion_point<'t>(scope: &Node<'t>) -> Option<Node<'t>> {
    let block = scope.field("body")?;
    let mut statements = block.named_children().filter(|n| n.kind() != "comment");
    let first = statements.next()?;
    if first.kind() == "expression_statement"
        && first
            .named_children()
            .next()
            .is_some_and(|n| matches!(n.kind().as_ref(), "string" | "concatenated_string"))
    {
        statements.next()
    } else {
        Some(first)
    }
}

pub(super) fn scope_allows_rewrite(scope: &Node<'_>) -> Option<()> {
    let full_src = scope.root().source();
    if !full_src.is_ascii()
        && scope
            .root()
            .root()
            .dfs()
            .any(|node| node.kind() == "identifier" && !node.text().is_ascii())
    {
        return None;
    }
    let scope_src = &full_src[scope.range()];
    if (scope_src.contains("locals")
        || scope_src.contains("vars")
        || scope_src.contains("exec")
        || scope_src.contains("eval")
        || scope_src.contains("_getframe")
        || scope_src.contains("currentframe"))
        && scope.dfs().any(|n| {
            n.kind() == "identifier"
                && matches!(
                    n.text().as_ref(),
                    "locals" | "vars" | "exec" | "eval" | "_getframe" | "currentframe"
                )
        })
    {
        return None;
    }
    Some(())
}
