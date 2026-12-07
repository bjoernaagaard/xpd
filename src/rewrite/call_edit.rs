//! Declarative, format-preserving Python call and argument rewrites.

use std::collections::BTreeMap;
use std::ops::Range;

use serde::Deserialize;

use crate::syntax::Node;
use crate::text_edit::Replacement;

/// Keyword argument to insert into a call.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct KwargInsert {
    pub(crate) name: String,
    pub(crate) value: String,
}

/// Converts a positional argument at `index` into keyword `name`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PositionalToKwarg {
    pub(crate) index: usize,
    pub(crate) name: String,
}

/// Upserts a keyword argument or replaces a positional argument at `positional_index`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ArgUpsert {
    pub(crate) name: String,
    pub(crate) value: String,
    #[serde(default)]
    pub(crate) positional_index: Option<usize>,
}

/// Declarative AST edits applied to a Python `call` expression.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CallEditSpec {
    #[serde(default)]
    pub(crate) rename_call: Option<String>,
    #[serde(default)]
    pub(crate) drop_method: bool,
    #[serde(default)]
    pub(crate) add_kwarg: Option<KwargInsert>,
    #[serde(default)]
    pub(crate) add_kwargs: Vec<KwargInsert>,
    #[serde(default)]
    pub(crate) set_kwarg: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) set_arg: Vec<ArgUpsert>,
    #[serde(default)]
    pub(crate) replace_positional: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) abs_kwarg: Vec<String>,
    #[serde(default)]
    pub(crate) rename_kwarg: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) delete_kwarg: Vec<String>,
    #[serde(default)]
    pub(crate) delete_positional: Vec<usize>,
    #[serde(default)]
    pub(crate) positional_to_kwarg: Option<PositionalToKwarg>,
}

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

/// Applies a declarative [`CallEditSpec`] to the call associated with `matched`.
pub(crate) fn apply_call_edit(
    spec: &CallEditSpec,
    matched: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let args = call.field("arguments")?;
    if args.kind() != "argument_list" {
        return None;
    }
    let items: Vec<Node<'_>> = args
        .named_children()
        .filter(|n| n.kind() != "comment")
        .collect();
    let existing_kwargs: Vec<String> = items
        .iter()
        .filter(|n| n.kind() == "keyword_argument")
        .filter_map(|n| n.field("name").map(|k| k.text().into_owned()))
        .collect();
    let has_dict_splat = items.iter().any(|n| n.kind() == "dictionary_splat");
    let mut edits = Vec::new();
    let mut pending_inserts: Vec<(String, String)> = Vec::new();
    apply_callee_and_kwarg_updates(spec, &call, &items, &existing_kwargs, &mut edits)?;
    apply_positional_and_deletes(spec, &args, &items, &existing_kwargs, source, &mut edits)?;
    apply_upserts_and_transforms(
        spec,
        &items,
        &existing_kwargs,
        &mut edits,
        &mut pending_inserts,
    )?;
    if let Some(insert) = &spec.add_kwarg {
        if has_dict_splat || existing_kwargs.iter().any(|k| k == &insert.name) {
            return None;
        }
        pending_inserts.push((insert.name.clone(), insert.value.clone()));
    }
    for insert in &spec.add_kwargs {
        if has_dict_splat {
            return None;
        }
        if !existing_kwargs.iter().any(|k| k == &insert.name) {
            pending_inserts.push((insert.name.clone(), insert.value.clone()));
        }
    }
    if !pending_inserts.is_empty() {
        if has_dict_splat {
            return None;
        }
        edits.push(insert_kwargs_batch(
            &args,
            &items,
            source,
            &pending_inserts,
        )?);
    }
    if edits.is_empty() {
        return None;
    }
    edits.sort_by_key(|r| (r.range.start, r.range.end));
    if edits.windows(2).any(|w| w[0].range.end > w[1].range.start) {
        return None;
    }
    Some(edits)
}

fn apply_callee_and_kwarg_updates(
    spec: &CallEditSpec,
    call: &Node<'_>,
    items: &[Node<'_>],
    existing_kwargs: &[String],
    edits: &mut Vec<Replacement>,
) -> Option<()> {
    if spec.drop_method
        && let Some(func) = call.field("function")
        && func.kind() == "attribute"
        && let Some(obj) = func.field("object")
    {
        edits.push(Replacement {
            range: func.range(),
            text: obj.text().into_owned(),
        });
    }
    if let Some(new_name) = &spec.rename_call {
        let func = call.field("function")?;
        if func.kind() == "attribute" && !new_name.contains('.') {
            let attr = func.field("attribute")?;
            if attr.text() != *new_name {
                edits.push(Replacement {
                    range: attr.range(),
                    text: new_name.clone(),
                });
            }
        } else if func.text() != *new_name {
            edits.push(Replacement {
                range: func.range(),
                text: new_name.clone(),
            });
        }
    }
    for (old, new) in &spec.rename_kwarg {
        if existing_kwargs.iter().any(|k| k == new) {
            return None;
        }
        for kw in items.iter().filter(|n| n.kind() == "keyword_argument") {
            if let Some(name_node) = kw.field("name")
                && name_node.text() == *old
            {
                edits.push(Replacement {
                    range: name_node.range(),
                    text: new.clone(),
                });
            }
        }
    }
    Some(())
}

fn apply_positional_and_deletes(
    spec: &CallEditSpec,
    args: &Node<'_>,
    items: &[Node<'_>],
    existing_kwargs: &[String],
    source: &str,
    edits: &mut Vec<Replacement>,
) -> Option<()> {
    let positional = positional_args(items);
    let has_other_ops = !spec.delete_kwarg.is_empty()
        || !spec.delete_positional.is_empty()
        || !spec.rename_kwarg.is_empty()
        || spec.rename_call.is_some();
    if let Some(pos) = &spec.positional_to_kwarg {
        if existing_kwargs.iter().any(|k| k == &pos.name) {
            if !has_other_ops {
                return None;
            }
        } else if let Some(arg) = positional.get(pos.index) {
            edits.push(Replacement {
                range: arg.range().start..arg.range().start,
                text: format!("{}=", pos.name),
            });
        } else if !has_other_ops {
            return None;
        }
    }
    let mut delete_indices: Vec<usize> = items
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            if item.kind() != "keyword_argument" {
                return None;
            }
            let name = item.field("name")?;
            spec.delete_kwarg
                .iter()
                .any(|kw| name.text() == *kw)
                .then_some(idx)
        })
        .collect();
    for &pos_idx in &spec.delete_positional {
        if pos_idx < positional.len() {
            delete_indices.push(pos_idx);
        }
    }
    delete_indices.sort_unstable();
    delete_indices.dedup();
    let mut run_idx = 0;
    while run_idx < delete_indices.len() {
        let first = delete_indices[run_idx];
        let mut last = first;
        while run_idx + 1 < delete_indices.len() && delete_indices[run_idx + 1] == last + 1 {
            run_idx += 1;
            last = delete_indices[run_idx];
        }
        edits.push(delete_argument_span(args, items, first, last, source)?);
        run_idx += 1;
    }
    Some(())
}

fn positional_args<'s, 'n>(items: &'s [Node<'n>]) -> Vec<&'s Node<'n>> {
    items
        .iter()
        .take_while(|n| {
            !matches!(
                n.kind().as_ref(),
                "keyword_argument" | "list_splat" | "dictionary_splat"
            )
        })
        .collect()
}

fn render_template(template: &str, positional: &[&Node<'_>], current: Option<&str>) -> String {
    let mut rendered = template.to_owned();
    if let Some(expr) = current {
        rendered = rendered.replace("{expr}", expr);
    }
    for (idx, arg) in positional.iter().enumerate() {
        let token = format!("{{arg{idx}}}");
        if rendered.contains(&token) {
            rendered = rendered.replace(&token, &arg.text());
        }
    }
    rendered
}

fn strip_unary_minus(node: &Node<'_>) -> Option<String> {
    if node.kind() != "unary_operator" {
        return None;
    }
    let op = node.field("operator")?;
    if op.text() != "-" {
        return None;
    }
    let arg = node.field("argument")?;
    Some(arg.text().into_owned())
}

fn apply_upserts_and_transforms(
    spec: &CallEditSpec,
    items: &[Node<'_>],
    existing_kwargs: &[String],
    edits: &mut Vec<Replacement>,
    pending_inserts: &mut Vec<(String, String)>,
) -> Option<()> {
    let positional = positional_args(items);
    for (kw_name, val_template) in &spec.set_kwarg {
        if let Some(kw) = items.iter().find(|n| {
            n.kind() == "keyword_argument" && n.field("name").is_some_and(|k| k.text() == *kw_name)
        }) {
            let val = kw.field("value")?;
            let replacement = render_template(val_template, &positional, Some(&val.text()));
            if val.text() != replacement {
                edits.push(Replacement {
                    range: val.range(),
                    text: replacement,
                });
            }
        } else {
            let replacement = render_template(val_template, &positional, None);
            pending_inserts.push((kw_name.clone(), replacement));
        }
    }
    for upsert in &spec.set_arg {
        if let Some(kw) = items.iter().find(|n| {
            n.kind() == "keyword_argument"
                && n.field("name").is_some_and(|k| k.text() == upsert.name)
        }) {
            let val = kw.field("value")?;
            let replacement = render_template(&upsert.value, &positional, Some(&val.text()));
            if val.text() != replacement {
                edits.push(Replacement {
                    range: val.range(),
                    text: replacement,
                });
            }
        } else if let Some(idx) = upsert.positional_index
            && let Some(arg) = positional.get(idx)
        {
            let replacement = render_template(&upsert.value, &positional, Some(&arg.text()));
            if arg.text() != replacement {
                edits.push(Replacement {
                    range: arg.range(),
                    text: replacement,
                });
            }
        } else if !existing_kwargs.iter().any(|k| k == &upsert.name) {
            let replacement = render_template(&upsert.value, &positional, None);
            pending_inserts.push((upsert.name.clone(), replacement));
        }
    }
    for (idx_key, val_template) in &spec.replace_positional {
        let Ok(idx) = idx_key.parse::<usize>() else {
            continue;
        };
        let Some(arg) = positional.get(idx) else {
            continue;
        };
        let replacement = render_template(val_template, &positional, Some(&arg.text()));
        if arg.text() != replacement {
            edits.push(Replacement {
                range: arg.range(),
                text: replacement,
            });
        }
    }
    apply_abs_and_unwraps(spec, items, &positional, edits);
    Some(())
}

fn apply_abs_and_unwraps(
    spec: &CallEditSpec,
    items: &[Node<'_>],
    _positional: &[&Node<'_>],
    edits: &mut Vec<Replacement>,
) {
    for kw_name in &spec.abs_kwarg {
        for kw in items.iter().filter(|n| n.kind() == "keyword_argument") {
            if kw.field("name").is_some_and(|k| k.text() == *kw_name)
                && let Some(val) = kw.field("value")
                && let Some(positive) = strip_unary_minus(&val)
            {
                edits.push(Replacement {
                    range: val.range(),
                    text: positive,
                });
            }
        }
    }
}

fn insert_kwargs_batch(
    args: &Node<'_>,
    items: &[Node<'_>],
    source: &str,
    entries: &[(String, String)],
) -> Option<Replacement> {
    let multiline = source[args.range()].contains('\n');
    let Some(last) = items.last() else {
        let joined = entries
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(", ");
        return insert_at_end_of_args(args, items, source, &joined);
    };
    if !multiline || entries.len() == 1 {
        let joined = entries
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(", ");
        return insert_at_end_of_args(args, items, source, &joined);
    }
    let item_indent = line_indent(source, last.range().start);
    let joined = entries
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(&format!(",\n{item_indent}"));
    insert_at_end_of_args(args, items, source, &joined)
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

fn line_indent(source: &str, offset: usize) -> &str {
    let line_start = source[..offset].rfind('\n').map_or(0, |pos| pos + 1);
    let prefix = &source[line_start..offset];
    let spaces = prefix
        .bytes()
        .take_while(|b| *b == b' ' || *b == b'\t')
        .count();
    &prefix[..spaces]
}
