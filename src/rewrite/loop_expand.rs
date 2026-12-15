//! Comprehension-to-loop expansion and dictionary unpacking structural rewrites.

use super::StructuralFix;
use super::native_fixes::{SHADOWED_BUILTINS, expression_word, identifier_word};
use super::scope::{fresh_name, replace_ranges};
use crate::codemod::files::is_valid_python_identifier;
use crate::names::FileIndex;
use crate::syntax::{Node, python_string_literal};

/// Names the local that a rewrite binds to `expr`, a comprehension or a call, after what it
/// holds: the keyword or dict key it is passed under (`f(names=[...])` -> `names`), the plural
/// of its item (`[row.name for row in rows]` -> `names`), `{value}_by_{key}` for a dict, or the
/// callee of a call (`build(rows)` -> `build_result`). `None` when the expression names nothing
/// or the name is taken, so the rewrite declines rather than write a placeholder.
pub(super) fn result_name(expr: &Node<'_>, index: &FileIndex<'_>) -> Option<String> {
    let label = |node: &Node<'_>| {
        node.parent().is_some_and(|parent| {
            ["name", "attribute"].into_iter().any(|field| {
                matches!(parent.kind().as_ref(), "keyword_argument" | "attribute")
                    && parent
                        .field(field)
                        .is_some_and(|held| held.range() == node.range())
            })
        })
    };
    let free = |name: String| {
        (is_valid_python_identifier(&name)
            && !SHADOWED_BUILTINS.contains(&name.as_str())
            && index.occurrences(&name).iter().all(label))
        .then_some(name)
    };
    let outer = match expr.parent() {
        Some(parent) if parent.kind() == "parenthesized_expression" => parent,
        _ => expr.clone(),
    };
    if let Some(parent) = outer.parent()
        && parent
            .field("value")
            .is_some_and(|value| value.range() == outer.range())
    {
        let given = match parent.kind().as_ref() {
            "keyword_argument" => parent.field("name").map(|name| name.text().into_owned()),
            "pair" => parent
                .field("key")
                .and_then(|key| python_string_literal(&key))
                .and_then(|key| identifier_word(&key)),
            _ => None,
        };
        if let Some(name) = given.and_then(free) {
            return Some(name);
        }
    }
    let name = match expr.kind().as_ref() {
        "call" => {
            let callee = expression_word(&expr.field("function")?)?;
            callee
                .strip_prefix("get_")
                .map_or_else(|| format!("{callee}_result"), str::to_owned)
        }
        "dictionary_comprehension" => {
            let body = expr.field("body")?;
            format!(
                "{}_by_{}",
                item_word(&body.field("value")?)?,
                item_word(&body.field("key")?)?
            )
        }
        _ => plural(&item_word(&expr.field("body")?)?)?,
    };
    free(name)
}

/// The noun that one item of a comprehension names: `row` for `row`, `row.strip()` or
/// `row["name"]` before `.strip()`, `name` for `row.name` and `row["name"]`.
fn item_word(node: &Node<'_>) -> Option<String> {
    let word = match node.kind().as_ref() {
        "identifier" => identifier_word(&node.text())?,
        "attribute" => identifier_word(&node.field("attribute")?.text())?,
        "subscript" => identifier_word(&python_string_literal(&node.field("subscript")?)?)?,
        "call" => {
            let function = node.field("function")?;
            if function.kind() != "attribute" {
                return None;
            }
            return item_word(&function.field("object")?);
        }
        "parenthesized_expression" => return item_word(&node.named_children().next()?),
        _ => return None,
    };
    (word.len() > 1 && !SHADOWED_BUILTINS.contains(&word.as_str())).then_some(word)
}

/// The plural of a singular noun, or `None` for a word that may be plural already.
fn plural(word: &str) -> Option<String> {
    if word.ends_with('s') {
        return None;
    }
    if ["x", "z", "ch", "sh"].iter().any(|end| word.ends_with(end)) {
        return Some(format!("{word}es"));
    }
    if let Some(stem) = word.strip_suffix('y')
        && !stem.ends_with(['a', 'e', 'i', 'o', 'u'])
    {
        return Some(format!("{stem}ies"));
    }
    Some(format!("{word}s"))
}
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

fn format_if_clause(clause: &Node<'_>, source: &str, indent: &str, depth: usize) -> Option<String> {
    let text = clause.text().into_owned();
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

/// Whether a dict comprehension's `key` and `value` can be evaluated in either order. The
/// comprehension evaluates the key first and `result[key] = value` the value first, so neither
/// may run code while the other reads something that code could change.
fn key_value_order_free(key: &Node<'_>, value: &Node<'_>) -> bool {
    let has = |node: &Node<'_>, kinds: &[&str]| {
        node.dfs()
            .any(|inner| kinds.contains(&inner.kind().as_ref()))
    };
    let runs = |node: &Node<'_>| has(node, &["call", "await", "named_expression"]);
    let reads = |node: &Node<'_>| runs(node) || has(node, &["subscript", "attribute"]);
    !((runs(key) && reads(value)) || (runs(value) && reads(key)))
}

/// The text of `node` for a statement of the loop body at `indent` and `pad`, in parentheses
/// when it spans lines without brackets of its own.
fn loop_expression(node: &Node<'_>, indent: &str, pad: &str) -> String {
    let text = node.text().into_owned();
    if text.contains('\n')
        && !matches!(
            node.kind().as_ref(),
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
}

/// The lines of the loop that builds `result` from the comprehension `expr`.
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
    let mut lines = Vec::new();
    let mut clauses = 0;
    let mut depth = 0;
    for clause in expr.named_children().skip(1) {
        let line = match clause.kind().as_ref() {
            "for_in_clause" => {
                clauses += 1;
                let target_indent = format!("{indent}{}", "    ".repeat(depth));
                let (line, opens) =
                    for_header(expr, &clause, scope, source, clauses, &target_indent)?;
                lines.push(format!("{}{line}", "    ".repeat(depth)));
                depth += usize::from(opens);
                continue;
            }
            "if_clause" => format_if_clause(&clause, source, indent, depth)?,
            _ => return None,
        };
        lines.push(format!("{}{line}", "    ".repeat(depth)));
        depth += 1;
    }
    let loops = lines
        .iter()
        .filter(|line| line.trim_start().starts_with("for "))
        .count();
    if loops == 0 || (matches!(rewrite, StructuralFix::NestedLoop) && clauses == 1) {
        return None;
    }
    if loops > 1
        && depth == lines.len()
        && let Some(group) = flattened_group(expr, &body)
    {
        let iterable = group.text().into_owned();
        let pad = "    ".repeat(lines.len() - 1);
        *lines.last_mut()? = format!("{pad}{result}.extend({iterable})");
        return Some(lines);
    }
    let pad = "    ".repeat(depth);
    let expression = |n: &Node<'_>| loop_expression(n, indent, &pad);
    if body.kind() == "pair" {
        let key = body.field("key")?;
        let value = body.field("value")?;
        if !key_value_order_free(&key, &value) {
            return None;
        }
        let key = expression(&key);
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

/// Whether the identifier `node`, outside `expr`, names a loop variable of another
/// comprehension, which binds it in its own scope so the expanded loop cannot change it.
fn comprehension_local(node: &Node<'_>, name: &str, expr: &Node<'_>) -> bool {
    node.ancestors()
        .take_while(|above| above.range() != expr.range())
        .filter(|above| {
            matches!(
                above.kind().as_ref(),
                "list_comprehension"
                    | "dictionary_comprehension"
                    | "set_comprehension"
                    | "generator_expression"
            )
        })
        .any(|comprehension| {
            let clauses: Vec<_> = comprehension
                .named_children()
                .filter(|clause| clause.kind() == "for_in_clause")
                .collect();
            let in_first_iterable = clauses
                .first()
                .and_then(|clause| clause.field("right"))
                .is_some_and(|iterable| iterable.range().contains(&node.range().start));
            !in_first_iterable
                && clauses.iter().any(|clause| {
                    clause.field("left").is_some_and(|left| {
                        left.dfs()
                            .any(|bound| crate::names::is_identifier_named(&bound, name))
                    })
                })
        })
}

/// The header of the loop for one `for` clause, and whether it opens a block. A clause over a
/// one-item list, `for k, v in [line.split("=", 1)]`, only binds names, so it becomes the
/// assignment `k, v = line.split("=", 1)`. `None` when a loop variable would overwrite a name
/// the function uses elsewhere, since a renamed copy such as `name_2` says nothing.
fn for_header(
    expr: &Node<'_>,
    clause: &Node<'_>,
    scope: &Node<'_>,
    source: &str,
    clauses: usize,
    target_indent: &str,
) -> Option<(String, bool)> {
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
    for name in left.dfs().filter(|n| n.kind() == "identifier") {
        let original = name.text();
        if clauses > 1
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
                && !comprehension_local(&n, &original, expr)
        });
        if collision {
            return None;
        }
    }
    let target = left.text().into_owned();
    let mut items = right.named_children();
    if matches!(right.kind().as_ref(), "list" | "tuple")
        && let (Some(item), None) = (items.next(), items.next())
        && !matches!(
            item.kind().as_ref(),
            "list_splat" | "dictionary_splat" | "comment"
        )
        && !item.text().contains('\n')
    {
        return Some((format!("{target} = {}", item.text().into_owned()), false));
    }
    let raw_iterable = right.text().into_owned();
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
    Some((format!("for {target} in {iterable}:"), true))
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
        || scope.kind() == "module"
        || direct_value(&stmt)?.range() != dict.range()
        || dict.named_children().last()?.range() != expr.range()
    {
        return None;
    }
    let assignment = stmt
        .named_children()
        .next()
        .filter(|node| node.kind() == "assignment")?;
    let target = accumulator_target(&assignment, &stmt, &scope)?;
    let comp = expr.named_children().next()?;
    let result = target.text();
    let prefix = &source[dict.range().start + 1..expr.range().start];
    let mut lines = vec![replace_ranges(
        source,
        stmt.range(),
        &[(
            dict.range(),
            format!("{{{}}}", prefix.trim().trim_end_matches(',')),
        )],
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
