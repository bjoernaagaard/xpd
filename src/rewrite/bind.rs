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

/// Whether evaluating `node` can run code, which could change what a name or attribute read
/// before or after it gives.
fn runs_code(node: &Node<'_>) -> bool {
    node.dfs().any(|inner| {
        matches!(
            inner.kind().as_ref(),
            "call" | "await" | "named_expression" | "yield" | "lambda"
        )
    })
}

/// Whether `name` is bound in the function around `statement` only to a list, dict or set it
/// builds itself. Built-in containers have read-only methods, so `name.append` is the same
/// bound method before and after any code runs.
fn builtin_container_local(name: &str, statement: &Node<'_>) -> bool {
    let Some(def) = super::scope::enclosing_def_or_class(statement)
        .filter(|def| def.kind() == "function_definition")
    else {
        return false;
    };
    if def.field("parameters").is_some_and(|parameters| {
        parameters
            .dfs()
            .any(|inner| crate::names::is_identifier_named(&inner, name))
    }) {
        return false;
    }
    let mut bound = false;
    for node in def.field("body").iter().flat_map(Node::dfs) {
        if !crate::names::is_identifier_named(&node, name) {
            continue;
        }
        let Some(parent) = node.parent() else {
            return false;
        };
        let assigned = parent.kind() == "assignment"
            && parent
                .field("left")
                .is_some_and(|left| left.range() == node.range());
        if assigned {
            let built = parent.field("right").is_some_and(|right| {
                matches!(
                    right.kind().as_ref(),
                    "list"
                        | "dictionary"
                        | "set"
                        | "list_comprehension"
                        | "dictionary_comprehension"
                        | "set_comprehension"
                )
            });
            if !built {
                return false;
            }
            bound = true;
        } else if matches!(
            parent.kind().as_ref(),
            "for_statement" | "for_in_clause" | "with_item" | "as_pattern" | "augmented_assignment"
        ) && parent
            .field("left")
            .is_some_and(|left| left.range() == node.range())
        {
            return false;
        }
    }
    bound
}

/// Whether the callee of the call that `expr` is passed to can be read after `expr` runs
/// instead of before, as Python does: a plain name that `expr` does not rebind, a method of a
/// string literal or of a list, dict or set the function builds, or any attribute when `expr`
/// runs no code. A rewrite that would have to bind the callee to a placeholder declines.
fn callee_order_free(callable: &Node<'_>, expr: &Node<'_>, statement: &Node<'_>) -> bool {
    match callable.kind().as_ref() {
        "identifier" => {
            let name = callable.text();
            !expr.dfs().any(|n| {
                n.kind() == "named_expression"
                    && n.field("name").is_some_and(|id| id.text() == name)
            })
        }
        "attribute" => {
            let Some(object) = callable.field("object") else {
                return false;
            };
            crate::syntax::python_string_literal(&object).is_some()
                || (object.kind() == "identifier"
                    && builtin_container_local(&object.text(), statement))
                || (!runs_code(expr)
                    && object.dfs().all(|inner| {
                        matches!(inner.kind().as_ref(), "identifier" | "attribute" | ".")
                    }))
        }
        _ => false,
    }
}

fn is_simple_prior_arg(prior: &Node<'_>, expr: &Node<'_>) -> bool {
    crate::syntax::python_string_literal(prior).is_some()
        || matches!(
            prior.kind().as_ref(),
            "integer" | "float" | "true" | "false" | "none"
        )
        || (prior.kind() == "identifier" && callee_order_free(prior, expr, prior))
        || (!runs_code(prior) && !runs_code(expr))
}

pub(super) fn bind_call_arguments(
    expr: &Node<'_>,
    value: &Node<'_>,
    statement: &Node<'_>,
    collected: &str,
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
            if callable.text().contains(char::is_whitespace)
                || !callee_order_free(&callable, expr, statement)
            {
                return None;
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
    if callable.text().contains(char::is_whitespace)
        || !callee_order_free(&callable, expr, statement)
    {
        return None;
    }
    for earlier in args
        .named_children()
        .take_while(|node| node.range() != argument.range())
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
        if !is_simple_prior_arg(&prior, expr) {
            return None;
        }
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
