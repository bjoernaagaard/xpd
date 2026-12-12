//! Comprehension-to-loop expansion and dictionary unpacking structural rewrites.

use super::StructuralFix;
use super::scope::{fresh_name, replace_ranges};
use crate::names::FileIndex;
use crate::syntax::Node;
/// Rebases continuation lines of a multi-line expression from the indentation of the line
/// containing `origin_start` onto `target_indent`, preserving nested relative indentation.
pub(super) fn rebase_multiline_indent(
    text: &str,
    source: &str,
    origin_start: usize,
    target_indent: &str,
) -> String {
    if !text.contains('\n') {
        return text.to_owned();
    }
    let line_start = source[..origin_start].rfind('\n').map_or(0, |pos| pos + 1);
    let orig_indent = source[line_start..origin_start]
        .bytes()
        .take_while(|b| *b == b' ' || *b == b'\t')
        .count();
    let mut lines = text.lines();
    let Some(first) = lines.next() else {
        return text.to_owned();
    };
    let mut out = String::with_capacity(text.len());
    out.push_str(first);
    for line in lines {
        out.push('\n');
        let trimmed = line.trim_start();
        if trimmed.is_empty() {
            continue;
        }
        let lead = line.len() - trimmed.len();
        let extra = lead.saturating_sub(orig_indent);
        out.push_str(target_indent);
        for _ in 0..extra {
            out.push(' ');
        }
        out.push_str(trimmed);
    }
    out
}

fn format_if_clause(
    clause: &Node<'_>,
    names: &std::collections::BTreeMap<String, String>,
    source: &str,
    indent: &str,
    depth: usize,
) -> Option<String> {
    let text = renamed(clause, names, source);
    if !text.contains('\n') {
        return Some(format!("{text}:"));
    }
    let cond = text.strip_prefix("if")?.trim();
    let pad_str = "    ".repeat(depth);
    let target_indent = format!("{indent}{pad_str}    ");
    let body = rebase_multiline_indent(cond, source, clause.range().start, &target_indent);
    Some(format!("if (\n{target_indent}{body}\n{indent}{pad_str}):"))
}

fn flattened_group<'t>(expr: &Node<'t>, body: &Node<'t>) -> Option<Node<'t>> {
    let inner = expr.named_children().last()?;
    if expr.kind() != "list_comprehension"
        || body.kind() != "identifier"
        || inner.kind() != "for_in_clause"
        || inner.field("left")?.text() != body.text()
    {
        return None;
    }
    inner.field("right").filter(|n| n.kind() == "identifier")
}

pub(super) fn inline_loop(
    index: &FileIndex<'_>,
    expr: &Node<'_>,
    source: &str,
    scope: &Node<'_>,
    result: &str,
    rewrite: StructuralFix,
    indent: &str,
) -> Option<Vec<String>> {
    let body = expr.field("body")?;
    if body.text().starts_with('*')
        || (expr.kind() == "dictionary_comprehension" && body.kind() != "pair")
    {
        return None;
    }
    if expr
        .dfs()
        .any(|n| n.kind() == "string" && n.text().contains('\n'))
    {
        return None;
    }
    if expr.dfs().skip(1).any(|n| n.kind() == "yield") {
        return None;
    }
    let mut names = std::collections::BTreeMap::new();
    let mut lines = Vec::new();
    let mut loops = 0;
    for (depth, clause) in expr.named_children().skip(1).enumerate() {
        let line = match clause.kind().as_ref() {
            "for_in_clause" => {
                loops += 1;
                let target_indent = format!("{indent}{}", "    ".repeat(depth));
                for_header(
                    index,
                    expr,
                    &clause,
                    scope,
                    source,
                    loops,
                    &target_indent,
                    &mut names,
                )?
            }
            "if_clause" => format_if_clause(&clause, &names, source, indent, depth)?,
            _ => return None,
        };
        lines.push(format!("{}{line}", "    ".repeat(depth)));
    }
    if loops == 0 || (matches!(rewrite, StructuralFix::NestedLoop) && loops == 1) {
        return None;
    }
    if loops > 1
        && let Some(group) = flattened_group(expr, &body)
    {
        let iterable = renamed(&group, &names, source);
        let pad = "    ".repeat(lines.len() - 1);
        *lines.last_mut()? = format!("{pad}{result}.extend({iterable})");
        return Some(lines);
    }
    let pad = "    ".repeat(lines.len());
    let expression = |n: &Node<'_>| {
        let text = renamed(n, &names, source);
        if text.contains('\n')
            && !matches!(
                n.kind().as_ref(),
                "call" | "tuple" | "list" | "dictionary" | "parenthesized_expression"
            )
        {
            let continuation = format!("\n{indent}{pad}    ");
            let expression = text
                .lines()
                .map(str::trim_start)
                .collect::<Vec<_>>()
                .join(&continuation);
            format!("({continuation}{expression}\n{indent}{pad})")
        } else {
            text
        }
    };
    if body.kind() == "pair" {
        let key = fresh_name(index, "item_key");
        lines.push(format!("{pad}{key} = {}", expression(&body.field("key")?)));
        let value = body.field("value")?;
        let value = if matches!(rewrite, StructuralFix::MergeDicts) {
            let merged = fresh_name(index, "merged");
            lines.extend(merge_item(&value, &merged, &pad, expression)?);
            merged
        } else {
            expression(&value)
        };
        lines.push(format!("{pad}{result}[{key}] = {value}"));
    } else {
        let item = if matches!(rewrite, StructuralFix::MergeDicts) {
            let item = fresh_name(index, "merged_item");
            lines.extend(merge_item(&body, &item, &pad, expression)?);
            item
        } else {
            expression(&body)
        };
        let method = if expr.kind() == "set_comprehension" {
            "add"
        } else {
            "append"
        };
        lines.push(format!("{pad}{result}.{method}({item})"));
    }
    Some(lines)
}

pub(super) fn accumulator_target<'t>(
    assignment: &Node<'t>,
    statement: &Node<'_>,
    scope: &Node<'_>,
) -> Option<Node<'t>> {
    let target = assignment.field("left")?;
    if target.kind() != "identifier"
        || statement
            .ancestors()
            .take_while(|node| node.range() != scope.range())
            .any(|node| matches!(node.kind().as_ref(), "try_statement" | "with_statement"))
    {
        return None;
    }
    let used = scope
        .dfs()
        .filter(|node| {
            node.range() != target.range()
                && crate::names::is_identifier_named(node, &target.text())
        })
        .any(|node| {
            node.range().start < statement.range().end
                || node
                    .ancestors()
                    .take_while(|parent| parent.range() != scope.range())
                    .any(|parent| {
                        matches!(
                            parent.kind().as_ref(),
                            "function_definition" | "lambda" | "generator_expression"
                        )
                    })
        });
    (!used).then_some(target)
}

fn renamed(
    node: &Node<'_>,
    names: &std::collections::BTreeMap<String, String>,
    source: &str,
) -> String {
    let edits = node
        .dfs()
        .filter(|n| n.kind() == "identifier")
        .filter_map(|n| {
            let replacement = names.get(n.text().as_ref())?;
            if n.parent().is_some_and(|p| {
                ["attribute", "name"]
                    .into_iter()
                    .any(|key| p.field(key).is_some_and(|attr| attr.range() == n.range()))
            }) {
                return None;
            }
            Some((n.range(), replacement.clone()))
        })
        .collect::<Vec<_>>();
    replace_ranges(source, node.range(), &edits)
}

#[expect(
    clippy::too_many_arguments,
    reason = "carries loop expansion context alongside target indentation"
)]
fn for_header(
    index: &FileIndex<'_>,
    expr: &Node<'_>,
    clause: &Node<'_>,
    scope: &Node<'_>,
    source: &str,
    loops: usize,
    target_indent: &str,
    names: &mut std::collections::BTreeMap<String, String>,
) -> Option<String> {
    let left = clause.field("left")?;
    let right = clause.field("right")?;
    if !matches!(
        left.kind().as_ref(),
        "identifier" | "pattern_list" | "tuple_pattern"
    ) || left.dfs().filter(Node::is_named).any(|n| {
        !matches!(
            n.kind().as_ref(),
            "identifier" | "pattern_list" | "tuple_pattern"
        )
    }) {
        return None;
    }
    let raw_iterable = renamed(&right, names, source);
    let mut iterable =
        rebase_multiline_indent(&raw_iterable, source, clause.range().start, target_indent);
    if iterable.contains('\n')
        && !matches!(
            right.kind().as_ref(),
            "call" | "tuple" | "list" | "dictionary" | "set" | "parenthesized_expression"
        )
    {
        iterable = format!("({iterable})");
    }
    for name in left.dfs().filter(|n| n.kind() == "identifier") {
        let original = name.text().into_owned();
        if loops > 1
            && expr
                .named_children()
                .skip(1)
                .take_while(|prev| prev.range().start <= clause.range().start)
                .any(|prev| {
                    prev.dfs().any(|n| {
                        crate::names::is_identifier_named(&n, &original)
                            && !left.range().contains(&n.range().start)
                    })
                })
        {
            return None;
        }
        let collision = scope.dfs().any(|n| {
            crate::names::is_identifier_named(&n, &original)
                && (!expr.range().contains(&n.range().start)
                    || right.range().contains(&n.range().start))
        });
        if !collision {
            continue;
        }
        if expr
            .dfs()
            .any(|n| n.kind() == "interpolation" && n.text().contains('='))
        {
            return None;
        }
        if expr.dfs().skip(1).any(|n| {
            matches!(
                n.kind().as_ref(),
                "list_comprehension"
                    | "dictionary_comprehension"
                    | "generator_expression"
                    | "set_comprehension"
            )
        }) {
            return None;
        }
        let base = match original.as_str() {
            "_" => "_unused".to_owned(),
            "collected" | "item" | "item_key" | "call_target" => {
                format!("loop_{original}")
            }
            _ if original.starts_with("argument_") => format!("loop_{original}"),
            _ => original.clone(),
        };
        let replacement = fresh_name(index, &base);
        if names.values().any(|used| used == &replacement) {
            return None;
        }
        names.insert(original, replacement);
    }
    Some(format!(
        "for {} in {iterable}:",
        renamed(&left, names, source)
    ))
}

pub(super) fn unpack(
    expr: &Node<'_>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<crate::text_edit::Replacement>> {
    use super::scope::{direct_value, enclosing_statement};
    let dict = expr.parent()?;
    let (stmt, scope, indent) = enclosing_statement(&dict, source)?;
    if dict.kind() != "dictionary"
        || direct_value(&stmt)?.range() != dict.range()
        || dict.named_children().last()?.range() != expr.range()
    {
        return None;
    }
    let comp = expr.named_children().next()?;
    let result = fresh_name(index, "collected");
    let prefix = &source[dict.range().start + 1..expr.range().start];
    let mut lines = vec![format!(
        "{result} = {{{}}}",
        prefix.trim().trim_end_matches(',')
    )];
    lines.extend(inline_loop(
        index,
        &comp,
        source,
        &scope,
        &result,
        StructuralFix::SingleLoop,
        indent,
    )?);
    lines.push(replace_ranges(
        source,
        stmt.range(),
        &[(dict.range(), result)],
    ));
    Some(vec![crate::text_edit::Replacement {
        range: stmt.range(),
        text: lines.join(&format!("\n{indent}")),
    }])
}

fn merge_item(
    dict: &Node<'_>,
    merged: &str,
    pad: &str,
    expression: impl Fn(&Node<'_>) -> String,
) -> Option<Vec<String>> {
    if dict.kind() != "dictionary" {
        return None;
    }
    let mut lines = vec![format!("{pad}{merged} = {{}}")];
    for entry in dict.named_children() {
        let update = match entry.kind().as_ref() {
            "dictionary_splat" => expression(&entry.named_children().next()?),
            "pair" => format!("{{{}}}", expression(&entry)),
            _ => return None,
        };
        lines.push(format!("{pad}{merged}.update({update})"));
    }
    Some(lines)
}
