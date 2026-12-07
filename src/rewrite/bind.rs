//! Expression binding and sort-order structural rewrites for Python comprehensions and calls.

use super::scope::fresh_name;
use crate::names::FileIndex;
use crate::syntax::Node;
fn can_hoist_eager(expr: &Node<'_>, value: &Node<'_>) -> bool {
    if matches!(
        value.kind().as_ref(),
        "boolean_operator" | "conditional_expression"
    ) {
        return false;
    }
    let all_eager = expr
        .ancestors()
        .take_while(|a| a.range() != value.range())
        .all(|a| {
            matches!(
                a.kind().as_ref(),
                "call"
                    | "argument_list"
                    | "keyword_argument"
                    | "attribute"
                    | "parenthesized_expression"
                    | "tuple"
                    | "list"
                    | "dictionary"
                    | "pair"
                    | "binary_operator"
                    | "unary_operator"
                    | "subscript"
                    | "slice"
            )
        });
    if !all_eager {
        return false;
    }
    !value.dfs().any(|n| {
        n.kind() == "call"
            && n.range().end <= expr.range().start
            && !expr.ancestors().any(|a| a.range() == n.range())
    })
}

fn direct_call_matches(value: &Node<'_>, call: &Node<'_>) -> Option<bool> {
    let mut receiver = value.clone();
    while receiver.kind() == "attribute" {
        receiver = receiver.field("object")?;
    }
    Some(receiver.range() == call.range())
}

fn needs_call_target_binding(callable: &Node<'_>, expr: &Node<'_>) -> bool {
    if callable.kind() != "identifier" {
        return true;
    }
    let name = callable.text();
    expr.dfs().any(|n| {
        n.kind() == "named_expression" && n.field("name").is_some_and(|id| id.text() == name)
    })
}

fn is_simple_prior_arg(prior: &Node<'_>, expr: &Node<'_>) -> bool {
    crate::syntax::python_string_literal(prior).is_some()
        || matches!(
            prior.kind().as_ref(),
            "integer" | "float" | "true" | "false" | "none"
        )
        || (prior.kind() == "identifier" && !needs_call_target_binding(prior, expr))
}

pub(super) fn bind_call_arguments(
    index: &FileIndex<'_>,
    expr: &Node<'_>,
    value: &Node<'_>,
    statement: &Node<'_>,
    collected: &str,
    lines: &mut Vec<String>,
    replacements: &mut Vec<(std::ops::Range<usize>, String)>,
) -> Option<()> {
    let argument = match expr.parent()? {
        keyword if keyword.kind() == "keyword_argument" => keyword,
        _ => expr.clone(),
    };
    let parent = argument.parent()?;
    if parent.kind() == "call"
        && expr.kind() == "generator_expression"
        && parent
            .field("arguments")
            .is_some_and(|a| a.range() == expr.range())
    {
        if direct_call_matches(value, &parent)? {
            let callable = parent.field("function")?;
            if !matches!(callable.kind().as_ref(), "identifier" | "attribute")
                || callable.text().contains(char::is_whitespace)
            {
                return None;
            }
            if needs_call_target_binding(&callable, expr) {
                let target = fresh_name(index, "call_target");
                lines.push(format!("{target} = {}", callable.text()));
                replacements.push((callable.range(), target));
            }
        } else if !can_hoist_eager(expr, value) {
            return None;
        }
        replacements.push((expr.range(), format!("({collected})")));
        return Some(());
    }
    let args = parent;
    let call = args.parent()?;
    if args.kind() != "argument_list"
        || call.kind() != "call"
        || args.named_children().any(|arg| {
            matches!(
                arg.kind().as_ref(),
                "list_splat" | "dictionary_splat" | "comment"
            )
        })
    {
        return None;
    }
    if !direct_call_matches(value, &call)? {
        if !can_hoist_eager(expr, value) {
            return None;
        }
        if args.named_children().count() == 1
            && argument.range() == expr.range()
            && expr.kind() == "generator_expression"
        {
            replacements.push((args.range(), format!("({collected})")));
        } else {
            replacements.push((expr.range(), collected.to_owned()));
        }
        return Some(());
    }
    let callable = call.field("function")?;
    if !matches!(callable.kind().as_ref(), "identifier" | "attribute")
        || callable.text().contains(char::is_whitespace)
    {
        return None;
    }
    if needs_call_target_binding(&callable, expr) {
        let target = fresh_name(index, "call_target");
        lines.push(format!("{target} = {}", callable.text()));
        replacements.push((callable.range(), target));
    }
    for (position, earlier) in args
        .named_children()
        .take_while(|node| node.range() != argument.range())
        .enumerate()
    {
        if (statement.kind() == "return_statement" && expr.kind() != "call")
            || matches!(
                earlier.kind().as_ref(),
                "dictionary_splat" | "list_splat" | "comment"
            )
        {
            return None;
        }
        let prior = if earlier.kind() == "keyword_argument" {
            earlier.field("value")?
        } else {
            earlier
        };
        if is_simple_prior_arg(&prior, expr) {
            continue;
        }
        let name = fresh_name(index, &format!("argument_{}", position + 1));
        lines.push(format!("{name} = {}", prior.text()));
        replacements.push((prior.range(), name));
    }
    if args.named_children().count() == 1 && argument.range() == expr.range() {
        replacements.push((args.range(), format!("({collected})")));
    } else {
        replacements.push((expr.range(), collected.to_owned()));
    }
    Some(())
}

pub(super) fn sort(
    spec: super::StructuralFix,
    matched: &ast_grep_core::NodeMatch<
        '_,
        ast_grep_core::tree_sitter::StrDoc<ast_grep_language::SupportLang>,
    >,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<crate::text_edit::Replacement>> {
    use super::StructuralFix;
    use super::scope::enclosing_statement;
    use crate::text_edit::Replacement;
    let (stmt, _, indent) = enclosing_statement(matched, source)?;
    if !matches!(
        stmt.kind().as_ref(),
        "return_statement" | "expression_statement"
    ) || matched
        .ancestors()
        .take_while(|a| a.range() != stmt.range())
        .any(|a| {
            matches!(
                a.kind().as_ref(),
                "lambda"
                    | "conditional_expression"
                    | "boolean_operator"
                    | "list_comprehension"
                    | "dictionary_comprehension"
                    | "set_comprehension"
                    | "generator_expression"
            )
        })
    {
        return None;
    }
    let env = matched.get_env();
    let x = env.get_match("X")?;
    if x.kind() != "identifier" {
        return None;
    }
    let x = x.text();
    let np = env.get_match("NP")?.text();
    let (prefix, value) = if matches!(spec, StructuralFix::Ranks) {
        let order = fresh_name(index, "order");
        let ranks = fresh_name(index, "ranks");
        (
            format!(
                "{order} = {np}.argsort({x})\n{indent}if {order}.ndim == 1:\n{indent}    {ranks} = {np}.empty_like({order})\n{indent}    {ranks}[{order}] = {np}.arange({order}.size)\n{indent}else:\n{indent}    {ranks} = {np}.argsort({order})"
            ),
            ranks,
        )
    } else {
        let k = env.get_match("K")?.text().parse::<usize>().ok()?;
        let idx = fresh_name(index, "idx");
        let values = fresh_name(index, "values");
        let smallest = matches!(spec, StructuralFix::Smallest);
        let (kth, slice) = if smallest {
            (k.checked_sub(1)?.to_string(), format!(":{k}"))
        } else {
            (format!("-{k}"), format!("-{k}:"))
        };
        let call = matched.dfs().find(|n| n.kind() == "call")?;
        let suffix = &source[call.range().end..matched.range().end];
        let reverse = if suffix
            .split_whitespace()
            .collect::<String>()
            .contains("[::-1]")
        {
            "[::-1]"
        } else {
            ""
        };
        (
            format!(
                "{values} = {np}.asarray({x})\n{indent}if {values}.ndim == 1 and {values}.size > {k}:\n{indent}    {idx} = {np}.argpartition({values}, {kth})[{slice}]\n{indent}    {idx} = {idx}[{np}.argsort({values}[{idx}])]{reverse}\n{indent}else:\n{indent}    {idx} = {np}.argsort({values})\n{indent}    {idx} = {idx}{suffix}"
            ),
            idx,
        )
    };
    Some(vec![
        Replacement {
            range: stmt.range().start..stmt.range().start,
            text: format!("{prefix}\n{indent}"),
        },
        Replacement {
            range: matched.range(),
            text: value,
        },
    ])
}
