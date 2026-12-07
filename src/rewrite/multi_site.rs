//! Multi-site single-file Python structural rewrites such as `__slots__` and front-insert.

use super::scope::{body_insertion_point, enclosing_def_or_class, indent_of, scope_allows_rewrite};
use crate::names::is_identifier_named;
use crate::syntax::Node;
use crate::text_edit::Replacement;
use std::collections::BTreeSet;

fn insert_before(node: &Node<'_>, source: &str, text: &str) -> Option<Replacement> {
    let offset = node.range().start;
    Some(Replacement {
        range: offset..offset,
        text: format!("{text}\n{}", indent_of(source, node)?),
    })
}

pub(super) fn front_insert(call: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    let attr = call.field("function")?;
    let list = attr.field("object")?;
    let method = attr.field("attribute")?;
    let statement = call.parent()?;
    let body = statement.parent()?;
    let loop_node = body.parent()?;
    let previous = loop_node.prev()?;
    if previous.kind() != "expression_statement" {
        return None;
    }
    let init = previous.named_children().next()?;
    let scope = enclosing_def_or_class(&loop_node).unwrap_or_else(|| loop_node.root().root());
    scope_allows_rewrite(&scope)?;
    if !matches!(scope.kind().as_ref(), "function_definition" | "module")
        || scope
            .dfs()
            .any(|n| matches!(n.kind().as_ref(), "nonlocal_statement" | "global_statement"))
    {
        return None;
    }
    let name = list.text();
    let initial = init.field("right")?;
    let empty = initial.kind() == "list" && initial.named_children().next().is_none()
        || initial.text() == "list()"
            && !scope.dfs().any(|n| {
                is_identifier_named(&n, "list")
                    && (crate::names::is_bound(&n) || crate::names::is_parameter_name(&n))
            });
    if statement.kind() != "expression_statement"
        || body.kind() != "block"
        || !matches!(
            loop_node.kind().as_ref(),
            "for_statement" | "while_statement"
        )
        || init.kind() != "assignment"
        || init.field("left")?.text() != name
        || !empty
        || loop_node
            .dfs()
            .filter(|n| is_identifier_named(n, &name))
            .count()
            != 1
        || loop_node.dfs().any(|n| {
            matches!(
                n.kind().as_ref(),
                "return_statement"
                    | "yield"
                    | "raise_statement"
                    | "try_statement"
                    | "function_definition"
                    | "else_clause"
                    | "await"
            )
        })
        || loop_node
            .ancestors()
            .any(|n| matches!(n.kind().as_ref(), "try_statement" | "with_statement"))
    {
        return None;
    }
    let indent = indent_of(source, &loop_node)?;
    let args = call.field("arguments")?;
    if args.dfs().any(|n| n.kind() == "comment") {
        return None;
    }
    let value = args.named_children().nth(1)?;
    let after = loop_node.range().end;
    let tail = source[after..].split('\n').next()?;
    if !tail.trim().is_empty() && !tail.trim_start().starts_with('#') {
        return None;
    }
    let offset = after + tail.len();
    Some(vec![
        Replacement {
            range: method.range().start..args.range().end,
            text: format!("append({})", value.text()),
        },
        Replacement {
            range: offset..offset,
            text: format!("\n{indent}{name}.reverse()"),
        },
    ])
}

pub(super) fn array_default(param: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    let function = param.parent()?.parent()?;
    if function.kind() != "function_definition" {
        return None;
    }
    scope_allows_rewrite(&function)?;
    let insert = body_insertion_point(&function)?;
    let name = param.field("name")?.text().into_owned();
    let value = param.field("value")?;
    let alias = value.field("function")?.field("object")?;
    if value
        .field("arguments")?
        .dfs()
        .filter(Node::is_named)
        .any(|n| {
            !matches!(
                n.kind().as_ref(),
                "argument_list"
                    | "integer"
                    | "float"
                    | "true"
                    | "false"
                    | "none"
                    | "list"
                    | "tuple"
                    | "string"
                    | "string_start"
                    | "string_content"
                    | "string_end"
            )
        })
        || function.dfs().any(|n| {
            is_identifier_named(&n, &alias.text())
                && (crate::names::is_bound(&n) || crate::names::is_parameter_name(&n))
        })
        || param.dfs().any(|n| n.kind() == "comment")
    {
        return None;
    }
    let parent_indent = indent_of(source, &function)?;
    let indent = indent_of(source, &insert)?;
    let step = indent.strip_prefix(parent_indent)?;
    if step.is_empty() {
        return None;
    }
    let binding = if let Some(ty) = param.field("type") {
        let ty = ty.text();
        if ty.contains(['\n', '"', '\'']) {
            return None;
        }
        format!("{name}: {ty} | None = None")
    } else {
        format!("{name}=None")
    };
    Some(vec![
        Replacement {
            range: param.range(),
            text: binding,
        },
        insert_before(
            &insert,
            source,
            &format!(
                "if {name} is None:\n{indent}{step}{name} = {}",
                value.text()
            ),
        )?,
    ])
}

pub(super) fn deprecated(call: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    let function = enclosing_def_or_class(call)?;
    let statement = call.parent()?;
    scope_allows_rewrite(&function)?;
    let at = body_insertion_point(&function)?;
    let args = call
        .field("arguments")?
        .named_children()
        .filter(|n| n.kind() != "comment")
        .collect::<Vec<_>>();
    let mut pos_args = Vec::new();
    let mut kw_category = None;
    for arg in &args {
        if arg.kind() == "keyword_argument" {
            let kw_name = arg.field("name")?.text();
            if kw_name == "category" {
                kw_category = arg.field("value");
            } else if kw_name != "stacklevel" {
                return None;
            }
        } else {
            pos_args.push(arg.clone());
        }
    }
    let message = pos_args.first()?;
    let category = match (pos_args.get(1), kw_category) {
        (Some(cat), None) if pos_args.len() == 2 => cat.clone(),
        (None, Some(cat)) if pos_args.len() == 1 => cat,
        _ => return None,
    };
    if call.field("function")?.text() != "warnings.warn"
        || category.text() != "DeprecationWarning"
        || crate::syntax::python_string_literal(message).is_none()
        || message.text().contains('\n')
        || function.kind() != "function_definition"
        || function.parent()?.kind() == "decorated_definition"
        || at.range() != statement.range()
        || statement.next().is_none()
        || call.root().root().dfs().any(|n| {
            is_identifier_named(&n, "warnings")
                && (crate::names::is_bound(&n) || crate::names::is_parameter_name(&n))
                && crate::names::import_binding(&n).as_deref() != Some("warnings")
        })
        || !call
            .root()
            .root()
            .named_children()
            .any(|n| n.text() == "import warnings" && n.range().end < function.range().start)
    {
        return None;
    }
    let start = statement.range().start - indent_of(source, &statement)?.len();
    let end = statement.range().end;
    let newline = source[end..].find('\n')?;
    let trailing = source[end..end + newline].trim();
    if !trailing.is_empty() && !trailing.starts_with('#') {
        return None;
    }
    Some(vec![
        insert_before(
            &function,
            source,
            &format!("@warnings.deprecated({})", message.text()),
        )?,
        Replacement {
            range: start..end + newline + 1,
            text: String::new(),
        },
    ])
}

fn base_fields(class: &Node<'_>) -> Option<BTreeSet<String>> {
    let base_name = class
        .field("superclasses")?
        .named_children()
        .next()?
        .text()
        .into_owned();
    let module = class.parent()?;
    if module.kind() != "module" {
        return None;
    }
    let mut bases = module.named_children().filter(|n| {
        n.kind() == "class_definition"
            && n.field("name").is_some_and(|name| name.text() == base_name)
    });
    let base = bases.next()?;
    if bases.next().is_some()
        || base.range().start >= class.range().start
        || base
            .field("superclasses")
            .is_some_and(|n| n.text() != "(object)")
    {
        return None;
    }
    let body = base.field("body")?;
    let assignment = body
        .named_children()
        .filter_map(|n| n.named_children().next())
        .find(|n| {
            n.kind() == "assignment"
                && n.field("left")
                    .is_some_and(|left| left.text() == "__slots__")
        })?;
    let value = assignment.field("right")?;
    if value.kind() == "string" {
        return Some(BTreeSet::from([crate::syntax::python_string_literal(
            &value,
        )?]));
    }
    if !matches!(value.kind().as_ref(), "tuple" | "list") {
        return None;
    }
    value
        .named_children()
        .map(|n| crate::syntax::python_string_literal(&n))
        .collect()
}

pub(super) fn slots(class: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    scope_allows_rewrite(class)?;
    let body = class.field("body")?;
    let at = body_insertion_point(class)?;
    let inherited = base_fields(class)?;
    let mut fields = BTreeSet::new();
    if body.dfs().any(|n| {
        n.kind() == "class_definition"
            || n.kind() == "identifier"
                && matches!(
                    n.text().as_ref(),
                    "setattr" | "__setattr__" | "__delattr__" | "__dict__" | "__weakref__"
                )
    }) {
        return None;
    }
    for method in body.named_children().filter(|n| n.kind() != "comment") {
        if matches!(method.kind().as_ref(), "pass_statement")
            || method.kind() == "expression_statement"
                && method
                    .named_children()
                    .next()
                    .is_some_and(|n| n.kind() == "string")
        {
            continue;
        }
        if method.kind() != "function_definition"
            || method.field("parameters")?.named_children().next()?.text() != "self"
        {
            return None;
        }
        for node in method.field("body")?.dfs() {
            if node.kind() == "function_definition" {
                return None;
            }
            if is_identifier_named(&node, "self") && node.parent()?.kind() != "attribute" {
                return None;
            }
            if node.kind() == "attribute" && node.field("object")?.text() == "self" {
                let parent = node.parent()?;
                if matches!(
                    parent.kind().as_ref(),
                    "pattern_list"
                        | "tuple_pattern"
                        | "list_pattern"
                        | "as_pattern_target"
                        | "delete_statement"
                ) {
                    return None;
                }
                if !parent
                    .field("left")
                    .is_some_and(|left| left.range() == node.range())
                {
                    continue;
                }
                if parent.kind() != "assignment" {
                    return None;
                }
                let field = node.field("attribute")?.text().into_owned();
                if field.starts_with("__")
                    || body
                        .named_children()
                        .any(|n| n.field("name").is_some_and(|name| name.text() == field))
                {
                    return None;
                }
                if inherited.contains(&field) {
                    continue;
                }
                fields.insert(format!("'{field}'"));
            }
        }
    }
    let comma = if fields.len() == 1 { "," } else { "" };
    Some(vec![insert_before(
        &at,
        source,
        &format!(
            "__slots__ = ({}{comma})",
            fields.into_iter().collect::<Vec<_>>().join(", ")
        ),
    )?])
}
