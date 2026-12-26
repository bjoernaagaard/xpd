//! Call edits for the fixers that still read the tree of ast-grep. The others use
//! [`xpd_fix::build::CallEditor`].

use std::ops::Range;

use crate::fix_plan::plan_ops::line_indent;
use crate::syntax::Node;
use crate::text_edit::Replacement;

/// Finds the enclosing `call` node for a matched call, callee attribute, or argument node.
pub(crate) fn target_call<'t>(node: &Node<'t>) -> Option<Node<'t>> {
    if node.kind() == "call" {
        return Some(node.clone());
    }
    if node.kind() == "expression_statement"
        && let Some(inner) = node.named_children().next()
        && inner.kind() == "call"
    {
        return Some(inner);
    }
    if node.kind() == "keyword_argument" {
        let args = node.parent()?;
        let call = args.parent()?;
        return (args.kind() == "argument_list" && call.kind() == "call").then_some(call);
    }
    let parent = node.parent()?;
    if parent.kind() == "call"
        && parent
            .field("function")
            .is_some_and(|f| f.range() == node.range())
    {
        return Some(parent);
    }
    if parent.kind() == "argument_list" {
        let call = parent.parent()?;
        return (call.kind() == "call").then_some(call);
    }
    if parent.kind() == "keyword_argument" {
        let args = parent.parent()?;
        let call = args.parent()?;
        return (args.kind() == "argument_list" && call.kind() == "call").then_some(call);
    }
    None
}

/// Takes every keyword in `names` out of `call`. `None` when it passes none of them, or when that
/// would lose a comment.
pub(crate) fn remove_kwargs(
    call: &Node<'_>,
    source: &str,
    names: &[&str],
) -> Option<Vec<Replacement>> {
    let args = call.field("arguments")?;
    if args.kind() != "argument_list" {
        return None;
    }
    let items: Vec<Node<'_>> = args
        .named_children()
        .filter(|n| n.kind() != "comment")
        .collect();
    let removed: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| {
            item.kind() == "keyword_argument"
                && item
                    .field("name")
                    .is_some_and(|name| names.contains(&name.text().as_ref()))
        })
        .map(|(index, _)| index)
        .collect();
    let edits: Option<Vec<Replacement>> = removed
        .chunk_by(|left, right| left + 1 == *right)
        .map(|run| delete_argument_span(&args, &items, run[0], run[run.len() - 1], source))
        .collect();
    edits.filter(|edits| !edits.is_empty())
}

/// Inserts `name=value` into `call`, preserving formatting, trailing commas, comments, and splats.
pub(crate) fn insert_kwarg(
    call: &Node<'_>,
    source: &str,
    name: &str,
    value: &str,
) -> Option<Replacement> {
    let args = call.field("arguments")?;
    if args.kind() != "argument_list" {
        return None;
    }
    let items: Vec<Node<'_>> = args
        .named_children()
        .filter(|n| n.kind() != "comment")
        .collect();
    if items.iter().any(|n| {
        n.kind() == "dictionary_splat"
            || n.kind() == "keyword_argument" && n.field("name").is_some_and(|k| k.text() == name)
    }) {
        return None;
    }
    let binding = format!("{name}={value}");
    insert_at_end_of_args(&args, &items, source, &binding)
}

/// Inserts `name=value` into `call` for an answered fix plan, placing it before any `**kwargs` splat.
pub(crate) fn insert_kwarg_allowing_splat(
    call: &Node<'_>,
    source: &str,
    name: &str,
    value: &str,
) -> Option<Replacement> {
    let args = call.field("arguments")?;
    if args.kind() != "argument_list" {
        return None;
    }
    let items: Vec<Node<'_>> = args
        .named_children()
        .filter(|n| n.kind() != "comment")
        .collect();
    if items.iter().any(|n| {
        n.kind() == "keyword_argument" && n.field("name").is_some_and(|k| k.text() == name)
    }) {
        return None;
    }
    let binding = format!("{name}={value}");
    if let Some(splat) = items.iter().find(|n| n.kind() == "dictionary_splat") {
        let pos = splat.range().start;
        let line_start = source[..pos].rfind('\n').map_or(0, |p| p + 1);
        let own_line = source[line_start..pos]
            .bytes()
            .all(|b| b == b' ' || b == b'\t');
        let text = if own_line {
            let indent = line_indent(source, pos);
            format!("{binding},\n{indent}")
        } else {
            format!("{binding}, ")
        };
        return Some(Replacement {
            range: pos..pos,
            text,
        });
    }
    insert_at_end_of_args(&args, &items, source, &binding)
}

/// Replaces the value of an existing keyword argument `name` in `call`.
pub(crate) fn replace_kwarg_value(call: &Node<'_>, name: &str, value: &str) -> Option<Replacement> {
    let args = call.field("arguments")?;
    let kw = args.named_children().find(|n| {
        n.kind() == "keyword_argument" && n.field("name").is_some_and(|k| k.text() == name)
    })?;
    let val = kw.field("value")?;
    if val.text() == value {
        return None;
    }
    Some(Replacement {
        range: val.range(),
        text: value.to_owned(),
    })
}

/// Inserts a positional expression `expr` at `index` (or at the end of positional arguments).
pub(crate) fn insert_positional_arg(
    call: &Node<'_>,
    source: &str,
    index: usize,
    expr: &str,
) -> Option<Replacement> {
    let args = call.field("arguments")?;
    if args.kind() != "argument_list" {
        return None;
    }
    let items: Vec<Node<'_>> = args
        .named_children()
        .filter(|n| n.kind() != "comment")
        .collect();
    let positional_count = items
        .iter()
        .take_while(|n| !matches!(n.kind().as_ref(), "keyword_argument" | "dictionary_splat"))
        .count();
    if index >= items.len() {
        return insert_at_end_of_args(&args, &items, source, expr);
    }
    let pos = index.min(positional_count);
    let target = &items[pos];
    Some(Replacement {
        range: target.range().start..target.range().start,
        text: format!("{expr}, "),
    })
}

fn insert_at_end_of_args(
    args: &Node<'_>,
    items: &[Node<'_>],
    source: &str,
    entry: &str,
) -> Option<Replacement> {
    let args_range = args.range();
    let close = args_range.end.checked_sub(1)?;
    if source.as_bytes().get(close) != Some(&b')') {
        return None;
    }
    let Some(last) = items.last() else {
        let open = args_range.start.checked_add(1)?;
        if source[open..close].contains('#') {
            return None;
        }
        return Some(Replacement {
            range: open..close,
            text: entry.to_owned(),
        });
    };
    let tail = &source[last.range().end..close];
    let trailing_comma = first_comma_outside_comments(tail);
    let multiline = source[args_range].contains('\n');
    if multiline {
        let item_indent = line_indent(source, last.range().start);
        let insert_pos = if let Some(comma) = trailing_comma {
            last.range().end + comma + 1
        } else {
            last.range().end
        };
        let prefix = if trailing_comma.is_some() { "" } else { "," };
        let trailing = if trailing_comma.is_some() { "," } else { "" };
        return Some(Replacement {
            range: insert_pos..insert_pos,
            text: format!("{prefix}\n{item_indent}{entry}{trailing}"),
        });
    }
    if let Some(comma) = trailing_comma {
        let insert_pos = last.range().end + comma + 1;
        Some(Replacement {
            range: insert_pos..insert_pos,
            text: format!(" {entry},"),
        })
    } else {
        Some(Replacement {
            range: last.range().end..last.range().end,
            text: format!(", {entry}"),
        })
    }
}

fn delete_argument_span(
    args: &Node<'_>,
    items: &[Node<'_>],
    first: usize,
    last: usize,
    source: &str,
) -> Option<Replacement> {
    let first_range = items[first].range();
    let last_range = items[last].range();
    let args_range = args.range();
    let close = args_range.end.checked_sub(1)?;
    if first == 0 && last + 1 == items.len() {
        let open = args_range.start.checked_add(1)?;
        if source[open..close].contains('#') {
            return None;
        }
        return Some(Replacement {
            range: open..close,
            text: String::new(),
        });
    }
    if last + 1 < items.len() {
        let next_start = items[last + 1].range().start;
        if source[first_range.start..next_start].contains('#') {
            return None;
        }
        return Some(Replacement {
            range: first_range.start..next_start,
            text: String::new(),
        });
    }
    let prev_end = items[first - 1].range().end;
    let between = &source[prev_end..first_range.start];
    if between.contains('#') || source[first_range.start..last_range.end].contains('#') {
        return None;
    }
    let comma = between.find(',')?;
    let tail = &source[last_range.end..close];
    let end = if let Some(trailing_comma) = tail.find(',')
        && !tail[..trailing_comma].contains('#')
    {
        last_range.end + trailing_comma + 1
    } else {
        last_range.end
    };
    let start = if source[args_range].contains('\n') && tail.contains(',') {
        prev_end + comma + 1
    } else {
        prev_end + comma
    };
    let delete_range: Range<usize> = start..end;
    Some(Replacement {
        range: delete_range,
        text: String::new(),
    })
}

fn first_comma_outside_comments(text: &str) -> Option<usize> {
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let code = line.split('#').next().unwrap_or("");
        if let Some(pos) = code.find(',') {
            return Some(offset + pos);
        }
        offset += line.len();
    }
    None
}
