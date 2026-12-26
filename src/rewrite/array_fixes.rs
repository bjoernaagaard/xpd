//! Structural Python autofixes for `NumPy`, Polars, and `SciPy` rules.

use std::collections::BTreeSet;
use std::ops::Range;

use ast_grep_core::{NodeMatch, tree_sitter::StrDoc};
use ast_grep_language::SupportLang;

use super::python_edit::{
    call_args, count_identifier_uses, dedup_replacements, delete_delimited_span, find_kw,
    format_pos_and_kwargs, full_stmt_removal_range, is_identifier_use, is_valid_py_ident,
    leaf_name, line_end_after, loop_has_control_escape, module_alias, module_import_alias,
    non_comment_children, rename_import_alias, replace_literal_ext, single_body_stmt,
    split_call_args, split_callee, validate_edits,
};
use super::scope::{
    enclosing_def_or_class, fresh_name, indent_of, replace_ranges, scope_allows_rewrite,
};
use crate::names::{FileIndex, is_bound, is_identifier_named, is_parameter_name, statement_around};
use crate::syntax::{Node, python_string_literal};
use crate::text_edit::Replacement;

/// Rewrites `import numpy as X` to `import numpy as np` and updates non-shadowed references.
pub(super) fn normalize_numpy_alias(
    matched: &Node<'_>,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    if matched.kind() != "aliased_import" {
        return None;
    }
    let import_stmt = matched.parent()?;
    if import_stmt.kind() != "import_statement" {
        return None;
    }
    let name_node = matched.field("name")?;
    let alias_node = matched.field("alias")?;
    if name_node.text() != "numpy" || alias_node.text() == "np" {
        return None;
    }
    rename_import_alias(
        &import_stmt,
        &alias_node,
        "np",
        alias_node.range(),
        "np",
        index,
    )
}

/// Drops an unknown option entry from `scipy.optimize.minimize(..., options=...)`.
pub(super) fn scipy_drop_unknown_option(
    matched: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let container = matched.parent()?;
    let valid_shape = (matched.kind() == "pair" && container.kind() == "dictionary")
        || (matched.kind() == "keyword_argument" && container.kind() == "argument_list");
    if !valid_shape {
        return None;
    }
    let items = non_comment_children(&container);
    let idx = items
        .iter()
        .position(|item| item.range() == matched.range())?;
    validate_edits(vec![delete_delimited_span(
        &container, &items, idx, idx, source,
    )?])
}

fn has_import_from(root: &Node<'_>, module: &str, symbol: &str) -> bool {
    root.named_children().any(|stmt| {
        stmt.kind() == "import_from_statement"
            && stmt
                .field("module_name")
                .is_some_and(|m| m.text() == module)
            && stmt
                .field_children("name")
                .any(|item| match item.kind().as_ref() {
                    "dotted_name" => item.text() == symbol,
                    "aliased_import" => item.field("alias").is_some_and(|a| a.text() == symbol),
                    _ => false,
                })
    })
}

pub(super) enum ImportPlan {
    Conflict,
    Present,
    Insert(Replacement),
}

pub(super) fn ensure_from_import(
    root: &Node<'_>,
    source: &str,
    module: &str,
    symbol: &str,
    index: &FileIndex<'_>,
) -> ImportPlan {
    if has_import_from(root, module, symbol) {
        return ImportPlan::Present;
    }
    if index
        .occurrences(symbol)
        .iter()
        .any(|n| is_bound(n) || is_parameter_name(n))
    {
        return ImportPlan::Conflict;
    }
    for stmt in root.named_children() {
        if stmt.kind() == "import_from_statement"
            && stmt
                .field("module_name")
                .is_some_and(|m| m.text() == module)
            && !stmt.children().any(|c| c.kind() == "wildcard_import")
            && !stmt.dfs().any(|c| c.kind() == "comment")
            && !stmt.text().contains('\n')
        {
            let Some(last) = stmt.field_children("name").last() else {
                continue;
            };
            let pos = last.range().end;
            return ImportPlan::Insert(Replacement {
                range: pos..pos,
                text: format!(", {symbol}"),
            });
        }
    }
    let last_import = root
        .named_children()
        .filter(|n| {
            matches!(
                n.kind().as_ref(),
                "import_statement" | "import_from_statement"
            )
        })
        .last();
    let offset = last_import.as_ref().map_or(0, |n| {
        let end = n.range().end;
        source
            .get(end..)
            .and_then(|s| s.find('\n'))
            .map_or(end, |off| end + off + 1)
    });
    let prefix = if last_import
        .as_ref()
        .is_some_and(|n| offset == n.range().end)
    {
        "\n"
    } else {
        ""
    };
    ImportPlan::Insert(Replacement {
        range: offset..offset,
        text: format!("{prefix}from {module} import {symbol}\n"),
    })
}

fn parse_range_call<'t>(node: &Node<'t>) -> Option<Vec<Node<'t>>> {
    if node.kind() != "call" {
        return None;
    }
    let func = node.field("function")?;
    if func.text() != "range" {
        return None;
    }
    let (pos, kw) = call_args(node)?;
    if !kw.is_empty() || pos.is_empty() || pos.len() > 3 {
        return None;
    }
    Some(pos)
}

fn insert_kwarg_into_call(
    call: &Node<'_>,
    source: &str,
    name: &str,
    value: &str,
) -> Option<String> {
    let rep = super::call_edit::insert_kwarg(call, source, name, value)?;
    let call_range = call.range();
    let mut out = String::with_capacity(call_range.len() + rep.text.len());
    out.push_str(&source[call_range.start..rep.range.start]);
    out.push_str(&rep.text);
    out.push_str(&source[rep.range.end..call_range.end]);
    Some(out)
}

fn append_text_with_edits(
    source: &str,
    node: &Node<'_>,
    edits: &[(Range<usize>, String)],
) -> String {
    let mut sorted = edits.to_vec();
    sorted.sort_by_key(|(r, _)| (r.start, r.end));
    replace_ranges(source, node.range(), &sorted)
}

fn extract_loop_var_and_iter<'t>(loop_node: &Node<'t>) -> Option<(String, Node<'t>)> {
    let (left, right) = if loop_node.kind() == "for_statement" {
        (loop_node.field("left")?, loop_node.field("right")?)
    } else {
        let mut clauses = loop_node
            .named_children()
            .filter(|n| matches!(n.kind().as_ref(), "for_in_clause" | "if_clause"));
        let clause = clauses.next()?;
        if clause.kind() != "for_in_clause" || clauses.next().is_some() {
            return None;
        }
        (clause.field("left")?, clause.field("right")?)
    };
    if left.kind() == "identifier" {
        return Some((left.text().into_owned(), right));
    }
    if matches!(left.kind().as_ref(), "pattern_list" | "tuple_pattern")
        && right.kind() == "call"
        && right
            .field("function")
            .is_some_and(|f| f.text() == "enumerate")
    {
        let mut vars = left.named_children();
        let first = vars.next()?;
        let second = vars.next()?;
        if vars.next().is_some() || first.kind() != "identifier" || second.text() != "_" {
            return None;
        }
        return Some((first.text().into_owned(), right));
    }
    None
}

fn rewrite_loop_container(
    loop_node: &Node<'_>,
    inner_expr: &Node<'_>,
    idx_var: &str,
    vectorized: &str,
) -> Option<Replacement> {
    if loop_node.kind() == "list_comprehension" {
        let body = loop_node.field("body")?;
        if body.range() != inner_expr.range() {
            return None;
        }
        return Some(Replacement {
            range: loop_node.range(),
            text: format!("{vectorized}.tolist()"),
        });
    }
    if loop_node.kind() != "for_statement" {
        return None;
    }
    let stmt = single_body_stmt(&loop_node.field("body")?)?;
    if stmt.kind() != "expression_statement" {
        return None;
    }
    let expr = stmt.named_children().next()?;
    if expr.kind() == "assignment" {
        let lhs = expr.field("left")?;
        let rhs = expr.field("right")?;
        if rhs.range() != inner_expr.range() || lhs.kind() != "subscript" {
            return None;
        }
        if lhs.field("subscript")?.text() != idx_var {
            return None;
        }
        let target = lhs.field("value")?.text();
        return Some(Replacement {
            range: loop_node.range(),
            text: format!("{target}[:] = {vectorized}"),
        });
    }
    if expr.kind() == "call" {
        let (Some(obj), method) = split_callee(&expr.field("function")?)? else {
            return None;
        };
        if method != "append" {
            return None;
        }
        let (pos, kw) = call_args(&expr)?;
        if !kw.is_empty() || pos.len() != 1 || pos.first()?.range() != inner_expr.range() {
            return None;
        }
        return Some(Replacement {
            range: loop_node.range(),
            text: format!("{obj}.extend({vectorized}.tolist())"),
        });
    }
    None
}

/// Vectorizes `sum(mat[i, idx[i]].item() for i in range(n))` and its non-`.item()` form into
/// `mat[np.arange(n), idx[:n]].sum().item()` or `.sum()`.
pub(super) fn numpy_indexed_sum_loop(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let call: &Node<'_> = matched;
    if call.kind() != "call" {
        return None;
    }
    let env = matched.get_env();
    let mat = env.get_match("MAT")?;
    let idx = env.get_match("IDX")?;
    let var = env.get_match("I")?;
    let n = env.get_match("N")?;
    let var_name = var.text();
    if count_identifier_uses(mat, &var_name) != 0
        || count_identifier_uses(idx, &var_name) != 0
        || count_identifier_uses(n, &var_name) != 0
    {
        return None;
    }
    let args = call.field("arguments")?;
    let generator = if args.kind() == "generator_expression" {
        args
    } else {
        args.named_children()
            .find(|ch| ch.kind() == "generator_expression")?
    };
    let clauses: Vec<Node<'_>> = generator
        .named_children()
        .filter(|ch| matches!(ch.kind().as_ref(), "for_in_clause" | "if_clause"))
        .collect();
    if clauses.len() != 1 || clauses[0].kind() != "for_in_clause" {
        return None;
    }
    let body = generator.field("body")?;
    let suffix = if body.kind() == "call" {
        let func = body.field("function")?;
        if func.kind() != "attribute" || func.field("attribute")?.text() != "item" {
            return None;
        }
        let (pos, kw) = call_args(&body)?;
        if !pos.is_empty() || !kw.is_empty() {
            return None;
        }
        ".sum().item()"
    } else if body.kind() == "subscript" {
        ".sum()"
    } else {
        return None;
    };
    let np = module_import_alias(index, "numpy")?;
    let mat_expr = parenthesize_for_subscript(mat);
    let idx_expr = parenthesize_for_subscript(idx);
    let n_text = n.text();
    let text = format!("{mat_expr}[{np}.arange({n_text}), {idx_expr}[:{n_text}]]{suffix}");
    Some(vec![Replacement {
        range: call.range(),
        text,
    }])
}

fn parenthesize_for_subscript(node: &Node<'_>) -> String {
    let text = node.text();
    if matches!(
        node.kind().as_ref(),
        "identifier" | "attribute" | "subscript" | "call" | "parenthesized_expression"
    ) {
        text.into_owned()
    } else {
        format!("({text})")
    }
}

pub(super) fn numpy_axis_reduce_loop(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let call: &Node<'_> = matched;
    if call.kind() != "call" {
        return None;
    }
    let func_text = call.field("function")?.text();
    let loop_node = call.ancestors().find(|a| {
        matches!(
            a.kind().as_ref(),
            "for_statement"
                | "list_comprehension"
                | "dictionary_comprehension"
                | "generator_expression"
        )
    })?;
    let (idx_var, iter_expr) = extract_loop_var_and_iter(&loop_node)?;
    if func_text == "np.linalg.norm" || func_text == "numpy.linalg.norm" {
        return axis_reduce_norm(call, &loop_node, &idx_var, &iter_expr, source);
    }
    if func_text == "np.corrcoef" || func_text == "numpy.corrcoef" {
        return axis_reduce_corrcoef(call, &loop_node, &idx_var, &iter_expr);
    }
    if func_text.ends_with(".sum")
        && call
            .field("arguments")
            .is_some_and(|a| a.text().contains("axis"))
    {
        return None;
    }
    axis_reduce_column(call, &loop_node, &idx_var, &iter_expr, source)
}

fn rewrite_call_with_axis(
    call: &Node<'_>,
    source: &str,
    axis: &str,
    mut sub_edits: Vec<(Range<usize>, String)>,
) -> Option<String> {
    sub_edits.sort_by_key(|(r, _)| (r.start, r.end));
    if sub_edits.windows(2).any(|w| w[0].0.end > w[1].0.start) {
        return None;
    }
    let mut adjusted = insert_kwarg_into_call(call, source, "axis", axis)?;
    let base_start = call.range().start;
    for (range, repl) in sub_edits.into_iter().rev() {
        let local_start = range.start.checked_sub(base_start)?;
        let local_end = range.end.checked_sub(base_start)?;
        if local_end > adjusted.len() {
            return None;
        }
        adjusted.replace_range(local_start..local_end, &repl);
    }
    Some(adjusted)
}

fn axis_reduce_column(
    call: &Node<'_>,
    loop_node: &Node<'_>,
    idx_var: &str,
    iter_expr: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let mut sub_edits = Vec::new();
    let mut array_name: Option<String> = None;
    for node in call.dfs() {
        if node.kind() != "subscript" {
            continue;
        }
        let val = node.field("value")?;
        let subs: Vec<Node<'_>> = node.field_children("subscript").collect();
        if subs.len() == 2
            && subs[0].kind() == "slice"
            && subs[0].text() == ":"
            && subs[1].text() == idx_var
        {
            if let Some(prev) = &array_name {
                if *prev != val.text() {
                    return None;
                }
            } else {
                array_name = Some(val.text().into_owned());
            }
            sub_edits.push((node.range(), val.text().into_owned()));
        }
    }
    let arr = array_name?;
    if !is_column_range(iter_expr, &arr) {
        return None;
    }
    if count_identifier_uses(call, idx_var) != sub_edits.len() {
        return None;
    }
    let adjusted = rewrite_call_with_axis(call, source, "0", sub_edits)?;
    let repl = rewrite_loop_container(loop_node, call, idx_var, &adjusted)?;
    Some(vec![repl])
}

fn is_column_range(iter_expr: &Node<'_>, arr: &str) -> bool {
    parse_range_call(iter_expr)
        .is_some_and(|pos| pos.len() == 1 && pos[0].text() == format!("{arr}.shape[1]"))
}

fn axis_reduce_corrcoef(
    call: &Node<'_>,
    loop_node: &Node<'_>,
    idx_var: &str,
    iter_expr: &Node<'_>,
) -> Option<Vec<Replacement>> {
    let (pos, kw) = call_args(call)?;
    if !kw.is_empty() || pos.len() != 2 {
        return None;
    }
    let first = &pos[0];
    let subs: Vec<Node<'_>> = first.field_children("subscript").collect();
    if first.kind() != "subscript"
        || subs.len() != 2
        || subs[0].text() != ":"
        || subs[1].text() != idx_var
    {
        return None;
    }
    let arr = first.field("value")?.text();
    let y = pos[1].text();
    if !is_column_range(iter_expr, &arr) || count_identifier_uses(&pos[1], idx_var) > 0 {
        return None;
    }
    let outer = call.parent()?;
    if outer.kind() != "subscript" {
        return None;
    }
    let outer_subs: Vec<Node<'_>> = outer.field_children("subscript").collect();
    if outer_subs.len() != 2 {
        return None;
    }
    let pair = (outer_subs[0].text(), outer_subs[1].text());
    if !((pair.0 == "0" && pair.1 == "1") || (pair.0 == "1" && pair.1 == "0")) {
        return None;
    }
    let func_text = call.field("function")?.text();
    let vec_expr = format!("{func_text}({arr}, {y}, rowvar=False)[-1, :-1]");
    let repl = rewrite_loop_container(loop_node, &outer, idx_var, &vec_expr)?;
    Some(vec![repl])
}

fn axis_reduce_norm(
    call: &Node<'_>,
    loop_node: &Node<'_>,
    idx_var: &str,
    iter_expr: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let (pos, kw) = call_args(call)?;
    if pos.is_empty() || find_kw(&kw, "axis").is_some() {
        return None;
    }
    let first_arg = &pos[0];
    let mut sub_edits = Vec::new();
    let mut arr_name: Option<String> = None;
    for node in first_arg.dfs() {
        if node.kind() != "subscript" {
            continue;
        }
        let subs: Vec<Node<'_>> = node.field_children("subscript").collect();
        if subs.len() == 1 && subs[0].text() == idx_var {
            let val = node.field("value")?.text().into_owned();
            if let Some(prev) = &arr_name {
                if *prev != val {
                    return None;
                }
            } else {
                arr_name = Some(val.clone());
            }
            sub_edits.push((node.range(), val));
        }
    }
    let arr = arr_name?;
    let range_args = parse_range_call(iter_expr)?;
    if range_args.len() != 1 {
        return None;
    }
    let bound = range_args[0].text();
    if bound != format!("len({arr})") && bound != format!("{arr}.shape[0]") {
        return None;
    }
    if count_identifier_uses(call, idx_var) != sub_edits.len() {
        return None;
    }
    let adjusted = rewrite_call_with_axis(call, source, "1", sub_edits)?;
    let repl = rewrite_loop_container(loop_node, call, idx_var, &adjusted)?;
    Some(vec![repl])
}

pub(super) fn numpy_file_roundtrip(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
) -> Option<Vec<Replacement>> {
    let read_call: &Node<'_> = matched;
    if read_call.kind() != "call" {
        return None;
    }
    let (Some(np_alias), read_fn) = split_callee(&read_call.field("function")?)? else {
        return None;
    };
    if !matches!(np_alias.as_str(), "np" | "numpy") {
        return None;
    }
    let is_text = matches!(read_fn.as_str(), "loadtxt" | "genfromtxt");
    let is_raw = read_fn == "fromfile";
    if !is_text && !is_raw {
        return None;
    }
    let format = if is_text {
        RoundtripFormat::Text
    } else {
        RoundtripFormat::Binary
    };
    let file_text = valid_roundtrip_read_file(read_call, format)?;
    let scope = enclosing_def_or_class(read_call).unwrap_or_else(|| read_call.root().root());
    scope_allows_rewrite(&scope)?;
    let mut edits = Vec::new();
    let mut found_write = false;
    let mut first_read_start: Option<usize> = None;
    for node in scope.dfs() {
        if node.kind() != "call" {
            continue;
        }
        let Some((Some(obj), attr)) = node.field("function").and_then(|f| split_callee(&f)) else {
            continue;
        };
        let Some((pos, kw)) = call_args(&node) else {
            continue;
        };
        if is_text && matches!(obj.as_str(), "np" | "numpy") && attr == "savetxt" {
            if pos.len() == 2 && kw.is_empty() && pos[0].text() == file_text {
                found_write = true;
                let file_arg = rename_ext_expr(&pos[0], ".npy", &mut edits, &scope)?;
                edits.push(Replacement {
                    range: node.range(),
                    text: format!("{obj}.save({file_arg}, {})", pos[1].text()),
                });
            }
        } else if is_raw
            && attr == "tofile"
            && pos.len() == 1
            && kw.is_empty()
            && pos[0].text() == file_text
        {
            found_write = true;
            let file_arg = rename_ext_expr(&pos[0], ".npy", &mut edits, &scope)?;
            edits.push(Replacement {
                range: node.range(),
                text: format!("{np_alias}.save({file_arg}, {obj})"),
            });
        } else if ((is_text && matches!(attr.as_str(), "loadtxt" | "genfromtxt"))
            || (is_raw && attr == "fromfile"))
            && matches!(obj.as_str(), "np" | "numpy")
            && pos.first().is_some_and(|p| p.text() == file_text)
        {
            valid_roundtrip_read_file(&node, format)?;
            first_read_start.get_or_insert(node.range().start);
            let file_arg = rename_ext_inline(&pos[0], ".npy");
            edits.push(Replacement {
                range: node.range(),
                text: format!("{obj}.load({file_arg})"),
            });
        }
    }
    if !found_write || first_read_start != Some(read_call.range().start) {
        return None;
    }
    dedup_replacements(edits)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RoundtripFormat {
    Text,
    Binary,
}

fn valid_roundtrip_read_file(call: &Node<'_>, format: RoundtripFormat) -> Option<String> {
    let (pos, kw) = call_args(call)?;
    let file_node = pos.first()?;
    if format == RoundtripFormat::Text && (!kw.is_empty() || pos.len() != 1) {
        return None;
    }
    if format == RoundtripFormat::Binary && (pos.len() != 1 || kw.iter().any(|(k, _)| k != "dtype"))
    {
        return None;
    }
    Some(file_node.text().into_owned())
}

fn rename_ext_inline(file_node: &Node<'_>, new_ext: &str) -> String {
    if let Some(renamed) =
        replace_literal_ext(file_node, &[".txt", ".bin", ".dat", ".csv"], new_ext)
    {
        return renamed;
    }
    file_node.text().into_owned()
}

fn rename_ext_expr(
    file_node: &Node<'_>,
    new_ext: &str,
    edits: &mut Vec<Replacement>,
    scope: &Node<'_>,
) -> Option<String> {
    if let Some(renamed) =
        replace_literal_ext(file_node, &[".txt", ".bin", ".dat", ".csv"], new_ext)
    {
        return Some(renamed);
    }
    let before = edits.len();
    if file_node.kind() == "identifier" {
        let var = file_node.text();
        for node in scope.dfs() {
            if node.kind() != "assignment" {
                continue;
            }
            if node.field("left").is_some_and(|l| l.text() == var)
                && let Some(rhs) = node.field("right")
            {
                for lit in rhs.dfs() {
                    if let Some(renamed) =
                        replace_literal_ext(&lit, &[".txt", ".bin", ".dat", ".csv"], new_ext)
                    {
                        edits.push(Replacement {
                            range: lit.range(),
                            text: renamed,
                        });
                    }
                }
            }
        }
    }
    (edits.len() > before).then(|| file_node.text().into_owned())
}

pub(super) fn numpy_growth_in_loop(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let assign: &Node<'_> = matched;
    if assign.kind() != "assignment" {
        return None;
    }
    let out_text = assign.field("left")?.text().into_owned();
    let call = assign.field("right")?;
    let (Some(np_alias), op) = split_callee(&call.field("function")?)? else {
        return None;
    };
    if !matches!(np_alias.as_str(), "np" | "numpy") || op == "stack" {
        return None;
    }
    let stmt = assign
        .parent()
        .filter(|p| p.kind() == "expression_statement")?;
    let loop_node = stmt
        .ancestors()
        .find(|a| matches!(a.kind().as_ref(), "for_statement" | "while_statement"))?;
    if loop_has_control_escape(&loop_node) {
        return None;
    }
    let indent = indent_of(source, &loop_node)?;
    let after_loop = line_end_after(&loop_node, source)?;
    let (after_loop, newline) = if source[..after_loop].ends_with('\r') {
        (after_loop - 1, "\r\n")
    } else {
        (after_loop, "\n")
    };
    let (pos, kw) = call_args(&call)?;
    let parts = fresh_name(index, "parts");
    let (init_line, push_stmt, combine_op, extra_kw) =
        build_numpy_growth_parts(&np_alias, &op, &out_text, &parts, &pos, &kw)?;
    Some(vec![
        Replacement {
            range: loop_node.range().start..loop_node.range().start,
            text: format!("{init_line}{newline}{indent}"),
        },
        Replacement {
            range: assign.range(),
            text: push_stmt,
        },
        Replacement {
            range: after_loop..after_loop,
            text: format!(
                "{newline}{indent}{out_text} = {np_alias}.{combine_op}({parts}{extra_kw})"
            ),
        },
    ])
}

fn build_numpy_growth_parts<'a>(
    np_alias: &str,
    op: &'a str,
    out_text: &str,
    parts: &str,
    pos: &[Node<'_>],
    kw: &[(String, Node<'_>)],
) -> Option<(String, String, &'a str, String)> {
    if op == "append" {
        if pos.len() != 2 || pos[0].text() != out_text {
            return None;
        }
        let piece = pos[1].text();
        if find_kw(kw, "axis").is_some() {
            return Some((
                format!("{parts} = [{out_text}]"),
                format!("{parts}.append({piece})"),
                "concatenate",
                format_kwargs(kw),
            ));
        }
        return Some((
            format!("{parts} = [{np_alias}.ravel({out_text})]"),
            format!("{parts}.append({np_alias}.ravel({piece}))"),
            "concatenate",
            String::new(),
        ));
    }
    let seq = pos.first()?;
    if !matches!(seq.kind().as_ref(), "list" | "tuple") {
        return None;
    }
    let items: Vec<Node<'_>> = seq.named_children().collect();
    if items.len() < 2
        || items[0].text() != out_text
        || items.iter().any(|item| item.kind() == "list_splat")
    {
        return None;
    }
    let push = if items.len() == 2 {
        format!("{parts}.append({})", items[1].text())
    } else {
        let rest: Vec<String> = items[1..].iter().map(|n| n.text().into_owned()).collect();
        format!("{parts}.extend([{}])", rest.join(", "))
    };
    Some((
        format!("{parts} = [{out_text}]"),
        push,
        op,
        format_pos_and_kwargs(&pos[1..], kw),
    ))
}

fn format_kwargs(kw: &[(String, Node<'_>)]) -> String {
    if kw.is_empty() {
        return String::new();
    }
    let joined: Vec<String> = kw
        .iter()
        .map(|(k, v)| format!("{k}={}", v.text()))
        .collect();
    format!(", {}", joined.join(", "))
}

pub(super) fn numpy_mask_per_label(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let comp: &Node<'_> = matched;
    if comp.kind() != "list_comprehension" {
        return None;
    }
    let args = comp.parent().filter(|p| p.kind() == "argument_list")?;
    let outer_call = args.parent().filter(|p| p.kind() == "call")?;
    let (pos, kw) = call_args(&outer_call)?;
    if !kw.is_empty() || pos.len() != 1 || pos[0].range() != comp.range() {
        return None;
    }
    let (Some(np_alias), _) = split_callee(&outer_call.field("function")?)? else {
        return None;
    };
    let (label_var, iter_expr) = extract_loop_var_and_iter(comp)?;
    let range_args = parse_range_call(&iter_expr)?;
    let range_text: Vec<String> = range_args.iter().map(|n| n.text().into_owned()).collect();
    let arange = format!("{np_alias}.arange({})[:, None]", range_text.join(", "));
    let body = comp.field("body")?;
    let mut cmp_edits = Vec::new();
    for node in body.dfs() {
        if node.kind() != "comparison_operator" {
            continue;
        }
        let parts: Vec<Node<'_>> = node.named_children().collect();
        if parts.len() != 2 {
            continue;
        }
        let op = source[parts[0].range().end..parts[1].range().start].trim();
        if op != "==" {
            continue;
        }
        if parts[1].text() == label_var {
            cmp_edits.push((node.range(), format!("{} == {arange}", parts[0].text())));
        } else if parts[0].text() == label_var {
            cmp_edits.push((node.range(), format!("{} == {arange}", parts[1].text())));
        }
    }
    if cmp_edits.is_empty() || count_identifier_uses(&body, &label_var) != cmp_edits.len() {
        return None;
    }
    let replaced = append_text_with_edits(source, &body, &cmp_edits);
    Some(vec![Replacement {
        range: outer_call.range(),
        text: replaced,
    }])
}

pub(super) fn numpy_random_draw_loop(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let loop_node: &Node<'_> = matched;
    if loop_node.kind() != "for_statement" {
        return None;
    }
    if loop_node.field("left")?.text() != "_" {
        return None;
    }
    let range_args = parse_range_call(&loop_node.field("right")?)?;
    if range_args.len() != 1 {
        return None;
    }
    let count = range_args[0].text();
    let stmt = single_body_stmt(&loop_node.field("body")?)?;
    if stmt.kind() != "expression_statement" {
        return None;
    }
    let append_call = stmt
        .named_children()
        .next()
        .filter(|n| n.kind() == "call")?;
    let (Some(out_var), append_name) = split_callee(&append_call.field("function")?)? else {
        return None;
    };
    if append_name != "append" {
        return None;
    }
    let (app_pos, app_kw) = call_args(&append_call)?;
    if !app_kw.is_empty() || app_pos.len() != 1 {
        return None;
    }
    let draw_call = &app_pos[0];
    if draw_call.kind() != "call" {
        return None;
    }
    let (Some(_rng), draw_name) = split_callee(&draw_call.field("function")?)? else {
        return None;
    };
    let max_pos = match draw_name.as_str() {
        "random" | "standard_normal" => 0,
        "exponential" | "poisson" | "choice" => 1,
        "uniform" | "normal" | "integers" | "lognormal" | "gamma" | "beta" | "binomial" => 2,
        _ => return None,
    };
    let (draw_pos, draw_kw) = call_args(draw_call)?;
    if draw_pos.len() > max_pos || find_kw(&draw_kw, "size").is_some() {
        return None;
    }
    if draw_name == "choice" && find_kw(&draw_kw, "replace").is_some_and(|v| v.kind() != "true") {
        return None;
    }
    let sized = insert_kwarg_into_call(draw_call, source, "size", &count)?;
    Some(vec![Replacement {
        range: loop_node.range(),
        text: format!("{out_var}.extend({sized}.tolist())"),
    }])
}

pub(super) fn numpy_rng_in_loop(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let call: &Node<'_> = matched;
    if call.kind() != "call" {
        return None;
    }
    let scope = enclosing_def_or_class(call).unwrap_or_else(|| call.root().root());
    scope_allows_rewrite(&scope)?;
    let outermost_loop = call
        .ancestors()
        .take_while(|a| a.range() != scope.range())
        .filter(|a| {
            matches!(
                a.kind().as_ref(),
                "for_statement"
                    | "while_statement"
                    | "list_comprehension"
                    | "set_comprehension"
                    | "dictionary_comprehension"
                    | "generator_expression"
            )
        })
        .last()?;
    let hoist_stmt = statement_around(outermost_loop.clone())?;
    let indent = indent_of(source, &hoist_stmt)?;
    if let Some(assign) = call.parent().filter(|p| p.kind() == "assignment")
        && assign
            .field("right")
            .is_some_and(|r| r.range() == call.range())
        && let Some(lhs) = assign.field("left").filter(|l| l.kind() == "identifier")
        && let Some(assign_stmt) = assign
            .parent()
            .filter(|p| p.kind() == "expression_statement")
        && let Some(block) = assign_stmt.parent().filter(|p| p.kind() == "block")
        && block
            .named_children()
            .filter(|c| c.kind() != "comment")
            .count()
            >= 2
    {
        let var = lhs.text();
        let bound_in_loop = outermost_loop
            .dfs()
            .filter(|n| is_identifier_named(n, &var) && is_bound(n))
            .count();
        if bound_in_loop == 1 {
            return Some(vec![
                Replacement {
                    range: hoist_stmt.range().start..hoist_stmt.range().start,
                    text: format!("{}\n{indent}", assign.text()),
                },
                Replacement {
                    range: full_stmt_removal_range(source, &assign_stmt)?,
                    text: String::new(),
                },
            ]);
        }
    }
    let var = fresh_name(index, "rng");
    Some(vec![
        Replacement {
            range: hoist_stmt.range().start..hoist_stmt.range().start,
            text: format!("{var} = {}\n{indent}", call.text()),
        },
        Replacement {
            range: call.range(),
            text: var,
        },
    ])
}

pub(super) fn numpy_element_loop(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let loop_node: &Node<'_> = matched;
    if loop_node.field("alternative").is_some()
        || loop_node.dfs().any(|node| {
            matches!(
                node.kind().as_ref(),
                "conditional_expression" | "boolean_operator" | "not_operator" | "else_clause"
            ) || (node.kind() == "call"
                && node
                    .field("function")
                    .is_some_and(|f| f.text() == "math.log")
                && call_args(&node).is_none_or(|(pos, kw)| pos.len() != 1 || !kw.is_empty()))
        })
    {
        return None;
    }
    let np_alias = module_alias(index, "numpy", "np");
    match loop_node.kind().as_ref() {
        "while_statement" => element_while_loop(loop_node, source, &np_alias),
        "for_statement" => {
            let right = loop_node.field("right")?;
            if right.kind() == "call"
                && let Some((Some(obj), attr)) =
                    right.field("function").and_then(|f| split_callee(&f))
                && matches!(obj.as_str(), "np" | "numpy")
            {
                if attr == "nditer" {
                    return element_nditer_loop(loop_node, &right, source, &np_alias);
                }
                if attr == "ndenumerate" {
                    return element_ndenumerate_loop(loop_node, &right, source, &np_alias);
                }
            }
            element_for_loop(loop_node, source, &np_alias)
        }
        _ => None,
    }
}

fn element_for_loop(
    loop_node: &Node<'_>,
    source: &str,
    np_alias: &str,
) -> Option<Vec<Replacement>> {
    let left = loop_node
        .field("left")
        .filter(|l| l.kind() == "identifier")?;
    let idx_var = left.text().into_owned();
    let range_args = parse_range_call(&loop_node.field("right")?)?;
    let slice_str = range_to_slice(&range_args)?;
    let arange_expr = range_to_arange(&range_args, np_alias);
    let stmt = single_body_stmt(&loop_node.field("body")?)?;
    let assign = stmt
        .named_children()
        .next()
        .filter(|n| stmt.kind() == "expression_statement" && n.kind() == "assignment")?;
    let lhs = assign.field("left")?;
    let rhs = assign.field("right")?;
    let lhs_vec = vectorize_lhs_subscript(&lhs, &idx_var, &slice_str, source)?;
    let rhs_vec =
        vectorize_element_expr(&rhs, &idx_var, &slice_str, &arange_expr, np_alias, source)?;
    Some(vec![Replacement {
        range: loop_node.range(),
        text: format!("{lhs_vec} = {rhs_vec}"),
    }])
}

fn element_while_loop(
    loop_node: &Node<'_>,
    source: &str,
    np_alias: &str,
) -> Option<Vec<Replacement>> {
    let cond = loop_node.field("condition")?;
    if cond.kind() != "comparison_operator" {
        return None;
    }
    let parts: Vec<Node<'_>> = cond.named_children().collect();
    if parts.len() != 2 || parts[0].kind() != "identifier" {
        return None;
    }
    if source[parts[0].range().end..parts[1].range().start].trim() != "<" {
        return None;
    }
    let idx_var = parts[0].text().into_owned();
    let end_expr = parts[1].text().into_owned();
    let body_node = loop_node.field("body")?;
    let mut body_stmts = body_node.named_children().filter(|n| n.kind() != "comment");
    let first = body_stmts.next()?;
    let second = body_stmts.next()?;
    if body_stmts.next().is_some() || second.text() != format!("{idx_var} += 1") {
        return None;
    }
    let prev = loop_node.prev()?;
    let prev_assign = prev
        .named_children()
        .next()
        .filter(|n| prev.kind() == "expression_statement" && n.kind() == "assignment")?;
    if prev_assign.field("left")?.text() != idx_var {
        return None;
    }
    let start_text = prev_assign.field("right")?.text();
    let (slice_str, arange_expr) = if start_text == "0" {
        (
            format!(":{end_expr}"),
            format!("{np_alias}.arange({end_expr})"),
        )
    } else {
        (
            format!("{start_text}:{end_expr}"),
            format!("{np_alias}.arange({start_text}, {end_expr})"),
        )
    };
    let assign = first
        .named_children()
        .next()
        .filter(|n| first.kind() == "expression_statement" && n.kind() == "assignment")?;
    let lhs_vec = vectorize_lhs_subscript(&assign.field("left")?, &idx_var, &slice_str, source)?;
    let rhs_vec = vectorize_element_expr(
        &assign.field("right")?,
        &idx_var,
        &slice_str,
        &arange_expr,
        np_alias,
        source,
    )?;
    Some(vec![Replacement {
        range: loop_node.range(),
        text: format!("{lhs_vec} = {rhs_vec}"),
    }])
}

fn element_nditer_loop(
    loop_node: &Node<'_>,
    right: &Node<'_>,
    source: &str,
    np_alias: &str,
) -> Option<Vec<Replacement>> {
    let iter_var = loop_node
        .field("left")
        .filter(|l| l.kind() == "identifier")?
        .text();
    let (pos, _) = call_args(right)?;
    if pos.len() != 1 {
        return None;
    }
    let arr_text = pos[0].text().into_owned();
    let stmt = single_body_stmt(&loop_node.field("body")?)?;
    let assign = stmt
        .named_children()
        .next()
        .filter(|n| stmt.kind() == "expression_statement" && n.kind() == "assignment")?;
    let lhs = assign.field("left")?;
    if lhs.text() != format!("{iter_var}[...]") && lhs.text() != format!("{iter_var}[()]") {
        return None;
    }
    let rhs = assign.field("right")?;
    let rhs_vec = substitute_scalar_var(&rhs, &iter_var, &arr_text, np_alias, source)?;
    Some(vec![Replacement {
        range: loop_node.range(),
        text: format!("{arr_text}[...] = {rhs_vec}"),
    }])
}

fn element_ndenumerate_loop(
    loop_node: &Node<'_>,
    right: &Node<'_>,
    source: &str,
    np_alias: &str,
) -> Option<Vec<Replacement>> {
    let left = loop_node.field("left")?;
    if !matches!(left.kind().as_ref(), "pattern_list" | "tuple_pattern") {
        return None;
    }
    let vars: Vec<Node<'_>> = left.named_children().collect();
    if vars.len() != 2 || vars[0].kind() != "identifier" || vars[1].kind() != "identifier" {
        return None;
    }
    let (idx_var, val_var) = (vars[0].text(), vars[1].text());
    let (pos, kw) = call_args(right)?;
    if pos.len() != 1 || !kw.is_empty() {
        return None;
    }
    if !matches!(
        pos[0].kind().as_ref(),
        "identifier" | "attribute" | "subscript"
    ) {
        return None;
    }
    let src_text = pos[0].text().into_owned();
    let stmt = single_body_stmt(&loop_node.field("body")?)?;
    let assign = stmt
        .named_children()
        .next()
        .filter(|n| stmt.kind() == "expression_statement" && n.kind() == "assignment")?;
    let lhs = assign.field("left")?;
    if lhs.kind() != "subscript" || lhs.field("subscript")?.text() != idx_var {
        return None;
    }
    let dst_text = lhs.field("value")?.text();
    let rhs = assign.field("right")?;
    if count_identifier_uses(&rhs, &idx_var) > 0 {
        return None;
    }
    let rhs_vec = substitute_scalar_var(&rhs, &val_var, &src_text, np_alias, source)?;
    Some(vec![Replacement {
        range: loop_node.range(),
        text: format!("{dst_text}[...] = {rhs_vec}"),
    }])
}

fn range_to_slice(args: &[Node<'_>]) -> Option<String> {
    if args.iter().any(|arg| arg.kind() == "unary_operator")
        || args
            .get(2)
            .is_some_and(|step| step.kind() != "integer" || step.text() == "0")
    {
        return None;
    }
    match args {
        [stop] => Some(format!(":{}", stop.text())),
        [start, stop] => Some(format!("{}:{}", start.text(), stop.text())),
        [start, stop, stride] => Some(format!(
            "{}:{}:{}",
            start.text(),
            stop.text(),
            stride.text()
        )),
        _ => None,
    }
}

fn range_to_arange(args: &[Node<'_>], np_alias: &str) -> String {
    let joined: Vec<String> = args.iter().map(|n| n.text().into_owned()).collect();
    format!("{np_alias}.arange({})", joined.join(", "))
}

fn vectorize_lhs_subscript(
    lhs: &Node<'_>,
    idx_var: &str,
    slice_str: &str,
    source: &str,
) -> Option<String> {
    if lhs.kind() != "subscript" {
        return None;
    }
    let subs: Vec<Node<'_>> = lhs.field_children("subscript").collect();
    let mut edits = Vec::new();
    for sub in &subs {
        if sub.kind() == "identifier" && sub.text() == idx_var {
            edits.push((sub.range(), slice_str.to_owned()));
        } else if count_identifier_uses(sub, idx_var) > 0 {
            return None;
        }
    }
    if edits.len() != 1 {
        return None;
    }
    Some(append_text_with_edits(source, lhs, &edits))
}

fn map_math_to_numpy(func_text: &str, np_alias: &str) -> Option<String> {
    if func_text == "abs" {
        return Some(format!("{np_alias}.abs"));
    }
    let rest = func_text.strip_prefix("math.")?;
    let mapped = match rest {
        "asin" => "arcsin",
        "acos" => "arccos",
        "atan" => "arctan",
        "atan2" => "arctan2",
        "asinh" => "arcsinh",
        "acosh" => "arccosh",
        "atanh" => "arctanh",
        "pow" => "power",
        other => other,
    };
    Some(format!("{np_alias}.{mapped}"))
}

fn vectorize_element_expr(
    rhs: &Node<'_>,
    idx_var: &str,
    slice_str: &str,
    arange_expr: &str,
    np_alias: &str,
    source: &str,
) -> Option<String> {
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    let mut covered: Vec<Range<usize>> = Vec::new();
    for node in rhs.dfs() {
        if covered
            .iter()
            .any(|r| r.start <= node.range().start && node.range().end <= r.end)
        {
            continue;
        }
        if node.kind() == "call" {
            let fn_node = node.field("function")?;
            let fn_text = fn_node.text();
            if matches!(fn_text.as_ref(), "min" | "max") {
                return None;
            }
            if let Some(mapped) = map_math_to_numpy(&fn_text, np_alias) {
                edits.push((fn_node.range(), mapped));
            }
            continue;
        }
        if node.kind() == "subscript" {
            let subs: Vec<Node<'_>> = node.field_children("subscript").collect();
            if subs.len() == 1 && subs[0].kind() == "identifier" && subs[0].text() == idx_var {
                let val = node.field("value")?.text();
                edits.push((node.range(), format!("{val}[{slice_str}]")));
                covered.push(node.range());
                continue;
            }
            if count_identifier_uses(&node, idx_var) > 0 {
                return None;
            }
        }
        if is_identifier_use(&node, idx_var) {
            edits.push((node.range(), arange_expr.to_owned()));
            covered.push(node.range());
        }
    }
    Some(append_text_with_edits(source, rhs, &edits))
}

fn substitute_scalar_var(
    rhs: &Node<'_>,
    var: &str,
    replacement: &str,
    np_alias: &str,
    source: &str,
) -> Option<String> {
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    for node in rhs.dfs() {
        if node.kind() == "call" {
            let fn_node = node.field("function")?;
            let fn_text = fn_node.text();
            if matches!(fn_text.as_ref(), "min" | "max") {
                return None;
            }
            if let Some(mapped) = map_math_to_numpy(&fn_text, np_alias) {
                edits.push((fn_node.range(), mapped));
            }
        } else if is_identifier_use(&node, var) {
            edits.push((node.range(), replacement.to_owned()));
        }
    }
    if edits.is_empty() {
        return None;
    }
    Some(append_text_with_edits(source, rhs, &edits))
}

pub(super) fn numpy_recurrence_loop(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let loop_node: &Node<'_> = matched;
    if loop_node.kind() != "for_statement" {
        return None;
    }
    let idx_var = loop_node
        .field("left")
        .filter(|l| l.kind() == "identifier")?
        .text();
    let range_args = parse_range_call(&loop_node.field("right")?)?;
    if range_args.len() != 2 || range_args[0].text() != "1" {
        return None;
    }
    let stop = range_args[1].text();
    let stmt = single_body_stmt(&loop_node.field("body")?)?;
    let assign = stmt
        .named_children()
        .next()
        .filter(|n| stmt.kind() == "expression_statement" && n.kind() == "assignment")?;
    let lhs = assign.field("left")?;
    if lhs.kind() != "subscript" || lhs.field("subscript")?.text() != idx_var {
        return None;
    }
    let out_name = lhs.field("value")?.text();
    let rhs = assign.field("right")?;
    let prev_pattern = format!("{out_name}[{idx_var} - 1]");
    let np_alias = module_alias(index, "numpy", "np");
    let (kind, other_node) = classify_recurrence_rhs(&rhs, &prev_pattern, source)?;
    let src_slice = recurrence_source_slice(&other_node, &idx_var, &stop)?;
    let expr = match kind {
        RecurrenceOp::Sum => format!("{out_name}[0] + {np_alias}.cumsum({src_slice})"),
        RecurrenceOp::Prod => format!("{out_name}[0] * {np_alias}.cumprod({src_slice})"),
        RecurrenceOp::Max => {
            format!("{np_alias}.maximum({out_name}[0], {np_alias}.maximum.accumulate({src_slice}))")
        }
        RecurrenceOp::Min => {
            format!("{np_alias}.minimum({out_name}[0], {np_alias}.minimum.accumulate({src_slice}))")
        }
    };
    Some(vec![Replacement {
        range: loop_node.range(),
        text: format!("{out_name}[1:{stop}] = {expr}"),
    }])
}

#[derive(Clone, Copy)]
enum RecurrenceOp {
    Sum,
    Prod,
    Max,
    Min,
}

fn classify_recurrence_rhs<'t>(
    rhs: &Node<'t>,
    prev_pat: &str,
    source: &str,
) -> Option<(RecurrenceOp, Node<'t>)> {
    if rhs.kind() == "binary_operator" {
        let left = rhs.field("left")?;
        let right = rhs.field("right")?;
        let op = source[left.range().end..right.range().start].trim();
        let kind = match op {
            "+" => RecurrenceOp::Sum,
            "*" => RecurrenceOp::Prod,
            _ => return None,
        };
        if normalize_ws(&left.text()) == prev_pat {
            return Some((kind, right));
        }
        if normalize_ws(&right.text()) == prev_pat {
            return Some((kind, left));
        }
        return None;
    }
    if rhs.kind() == "call" {
        let fn_text = rhs.field("function")?.text();
        let kind = match fn_text.as_ref() {
            "max" | "np.maximum" | "numpy.maximum" => RecurrenceOp::Max,
            "min" | "np.minimum" | "numpy.minimum" => RecurrenceOp::Min,
            _ => return None,
        };
        let (pos, kw) = call_args(rhs)?;
        if !kw.is_empty() || pos.len() != 2 {
            return None;
        }
        if normalize_ws(&pos[0].text()) == prev_pat {
            return Some((kind, pos[1].clone()));
        }
        if normalize_ws(&pos[1].text()) == prev_pat {
            return Some((kind, pos[0].clone()));
        }
    }
    None
}

fn recurrence_source_slice(node: &Node<'_>, idx_var: &str, stop: &str) -> Option<String> {
    if node.kind() != "subscript" {
        return None;
    }
    let val = node.field("value")?.text();
    let sub = node.field("subscript")?;
    let sub_norm = normalize_ws(&sub.text());
    if sub_norm == idx_var {
        return Some(format!("{val}[1:{stop}]"));
    }
    if sub_norm == format!("{idx_var} - 1") {
        if let Some(stem) = stop.strip_suffix(" + 1") {
            return Some(format!("{val}[:{stem}]"));
        }
        return Some(format!("{val}[:{stop} - 1]"));
    }
    None
}

fn normalize_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn polars_collect_in_loop(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let call: &Node<'_> = matched;
    if call.kind() != "call" {
        return None;
    }
    let (Some(lf_expr), method) = split_callee(&call.field("function")?)? else {
        return None;
    };
    if method != "collect" {
        return None;
    }
    let (pos, kw) = call_args(call)?;
    if !pos.is_empty() {
        return None;
    }
    let pl_alias = module_alias(index, "polars", "pl");
    let kw_suffix = format_kwargs(&kw);
    let loop_node = call
        .ancestors()
        .find(|a| matches!(a.kind().as_ref(), "for_statement" | "list_comprehension"))?;
    if loop_node.kind() == "list_comprehension" {
        let body = loop_node.field("body")?;
        if body.range() != call.range() {
            return None;
        }
        let end = loop_node.range().end.checked_sub(1)?;
        let clauses = &source[body.range().end..end];
        return Some(vec![Replacement {
            range: loop_node.range(),
            text: format!("{pl_alias}.collect_all([{lf_expr}{clauses}]{kw_suffix})"),
        }]);
    }
    let stmt = single_body_stmt(&loop_node.field("body")?)?;
    if stmt.kind() != "expression_statement" {
        return None;
    }
    let inner = stmt.named_children().next()?;
    let left = loop_node.field("left")?.text();
    let right = loop_node.field("right")?.text();
    if inner.range() == call.range() {
        return Some(vec![Replacement {
            range: loop_node.range(),
            text: format!("{pl_alias}.collect_all([{lf_expr} for {left} in {right}]{kw_suffix})"),
        }]);
    }
    if inner.kind() == "call"
        && let Some((Some(out), attr)) = inner.field("function").and_then(|f| split_callee(&f))
        && attr == "append"
    {
        let (app_pos, app_kw) = call_args(&inner)?;
        if app_kw.is_empty() && app_pos.len() == 1 && app_pos[0].range() == call.range() {
            return Some(vec![Replacement {
                range: loop_node.range(),
                text: format!(
                    "{out}.extend({pl_alias}.collect_all([{lf_expr} for {left} in {right}]{kw_suffix}))"
                ),
            }]);
        }
    }
    None
}

pub(super) fn polars_concat_in_loop(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let assign: &Node<'_> = matched;
    if assign.kind() != "assignment" {
        return None;
    }
    let out_text = assign.field("left")?.text().into_owned();
    let call = assign.field("right").filter(|r| r.kind() == "call")?;
    let fn_text = call.field("function")?.text().into_owned();
    let (pos, kw) = call_args(&call)?;
    let seq = pos
        .first()
        .filter(|n| matches!(n.kind().as_ref(), "list" | "tuple"))?;
    let items: Vec<Node<'_>> = seq.named_children().collect();
    if items.len() != 2 || items[0].text() != out_text {
        return None;
    }
    let piece = items[1].text();
    let stmt = assign
        .parent()
        .filter(|p| p.kind() == "expression_statement")?;
    let loop_node = stmt
        .ancestors()
        .find(|a| matches!(a.kind().as_ref(), "for_statement" | "while_statement"))?;
    if loop_has_control_escape(&loop_node) || count_identifier_uses(&loop_node, &out_text) != 2 {
        return None;
    }
    let indent = indent_of(source, &loop_node)?;
    let after_loop = line_end_after(&loop_node, source)?;
    let frames = fresh_name(index, "frames");
    let extra = format_pos_and_kwargs(&pos[1..], &kw);
    Some(vec![
        Replacement {
            range: loop_node.range().start..loop_node.range().start,
            text: format!("{frames} = [{out_text}]\n{indent}"),
        },
        Replacement {
            range: assign.range(),
            text: format!("{frames}.append({piece})"),
        },
        Replacement {
            range: after_loop..after_loop,
            text: format!("\n{indent}{out_text} = {fn_text}({frames}{extra})"),
        },
    ])
}

pub(super) fn polars_groupby_join_over(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    _source: &str,
) -> Option<Vec<Replacement>> {
    let join_call: &Node<'_> = matched;
    if join_call.kind() != "call" {
        return None;
    }
    let (Some(df_text), join_attr) = split_callee(&join_call.field("function")?)? else {
        return None;
    };
    if join_attr != "join" {
        return None;
    }
    let (join_pos, join_kw) = call_args(join_call)?;
    if join_pos.len() > 3 {
        return None;
    }
    let agg_call = join_pos.first().filter(|n| n.kind() == "call")?;
    let how_arg = find_kw(&join_kw, "how").or_else(|| join_pos.get(2));
    if let Some(how) = how_arg
        && !python_string_literal(how).is_some_and(|val| matches!(val.as_str(), "left" | "inner"))
    {
        return None;
    }
    if find_kw(&join_kw, "suffix").is_some()
        || find_kw(&join_kw, "left_on").is_some()
        || find_kw(&join_kw, "right_on").is_some()
    {
        return None;
    }
    let agg_fn = agg_call
        .field("function")
        .filter(|f| f.kind() == "attribute")?;
    if agg_fn.field("attribute")?.text() != "agg" {
        return None;
    }
    let gb_call = agg_fn.field("object").filter(|o| o.kind() == "call")?;
    let (Some(gb_df), gb_attr) = split_callee(&gb_call.field("function")?)? else {
        return None;
    };
    if gb_attr != "group_by" || gb_df != df_text {
        return None;
    }
    let (gb_pos, _gb_kw) = call_args(&gb_call)?;
    if gb_pos.is_empty() {
        return None;
    }
    let on_node = find_kw(&join_kw, "on").or_else(|| join_pos.get(1))?;
    let gb_keys = gb_pos
        .iter()
        .map(|n| n.text().into_owned())
        .collect::<Vec<_>>()
        .join(", ");
    if !join_keys_match(&gb_pos, on_node) {
        return None;
    }
    let (agg_pos, agg_kw) = call_args(agg_call)?;
    if agg_pos.is_empty() && agg_kw.is_empty() {
        return None;
    }
    let mut out_args = Vec::new();
    for expr in &agg_pos {
        if expr.kind() != "call" || leaf_name(&expr.field("function")?)? != "alias" {
            return None;
        }
        out_args.push(apply_over_to_polars_expr(expr, &gb_keys));
    }
    for (k, v) in &agg_kw {
        out_args.push(format!("{k}={}", apply_over_to_polars_expr(v, &gb_keys)));
    }
    Some(vec![Replacement {
        range: join_call.range(),
        text: format!("{df_text}.with_columns({})", out_args.join(", ")),
    }])
}

fn polars_created_columns(args: &Node<'_>) -> Option<Vec<String>> {
    let mut cols = Vec::new();
    for item in args.named_children().filter(|c| c.kind() != "comment") {
        if matches!(item.kind().as_ref(), "list_splat" | "dictionary_splat") {
            return None;
        }
        if item.kind() == "keyword_argument" {
            cols.push(item.field("name")?.text().into_owned());
            continue;
        }
        if item.kind() == "call"
            && let Some(func) = item.field("function").filter(|f| f.kind() == "attribute")
            && func.field("attribute").is_some_and(|a| a.text() == "alias")
            && let Some((pos, _)) = call_args(&item)
            && let Some(first) = pos.first()
            && let Some(name) = python_string_literal(first)
        {
            cols.push(name);
            continue;
        }
        return None;
    }
    Some(cols)
}

fn polars_args_read_any(args: &Node<'_>, created: &[String]) -> bool {
    for node in args.dfs() {
        if matches!(node.kind().as_ref(), "list_splat" | "dictionary_splat") {
            return true;
        }
        if node.kind() == "call"
            && let Some(func) = node.field("function").filter(|f| f.kind() == "attribute")
            && func
                .field("attribute")
                .is_some_and(|a| matches!(a.text().as_ref(), "all" | "exclude"))
        {
            return true;
        }
        if node.kind() == "attribute"
            && node
                .field("object")
                .and_then(|obj| leaf_name(&obj))
                .as_deref()
                == Some("col")
            && node
                .field("attribute")
                .is_some_and(|attr| created.iter().any(|c| c == attr.text().as_ref()))
        {
            return true;
        }
        if node.kind() == "string"
            && let Some(val) = python_string_literal(&node)
            && created.iter().any(|c| c == &val)
        {
            return true;
        }
        if node.kind() == "keyword_argument"
            && let Some(name) = node.field("name")
            && created.iter().any(|c| c == name.text().as_ref())
        {
            return true;
        }
    }
    false
}

pub(super) fn polars_sequential_with_columns(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let outer: &Node<'_> = matched;
    if outer.kind() != "call" {
        return None;
    }
    let outer_fn = outer
        .field("function")
        .filter(|f| f.kind() == "attribute")?;
    if outer_fn.field("attribute")?.text() != "with_columns" {
        return None;
    }
    let inner = outer_fn.field("object").filter(|o| o.kind() == "call")?;
    let inner_fn = inner
        .field("function")
        .filter(|f| f.kind() == "attribute")?;
    if inner_fn.field("attribute")?.text() != "with_columns" {
        return None;
    }
    let receiver = inner_fn.field("object")?;
    let inner_args = inner.field("arguments")?;
    let outer_args = outer.field("arguments")?;
    let created = polars_created_columns(&inner_args)?;
    if polars_args_read_any(&outer_args, &created) {
        return None;
    }
    let inner_has_kw = inner_args
        .named_children()
        .any(|c| c.kind() == "keyword_argument");
    let outer_has_pos = outer_args
        .named_children()
        .any(|c| !matches!(c.kind().as_ref(), "keyword_argument" | "comment"));
    if inner_has_kw && outer_has_pos {
        return None;
    }
    let one = source
        .get(inner_args.range().start + 1..inner_args.range().end.checked_sub(1)?)?
        .trim()
        .trim_end_matches(',');
    let two = source
        .get(outer_args.range().start + 1..outer_args.range().end.checked_sub(1)?)?
        .trim()
        .trim_end_matches(',');
    if one.is_empty() || two.is_empty() {
        return None;
    }
    Some(vec![Replacement {
        range: outer.range(),
        text: format!("{}.with_columns({one}, {two})", receiver.text()),
    }])
}

fn join_keys_match(gb_pos: &[Node<'_>], on_node: &Node<'_>) -> bool {
    if gb_pos.len() == 1 && gb_pos[0].text() == on_node.text() {
        return true;
    }
    if matches!(on_node.kind().as_ref(), "list" | "tuple") {
        let on_items: Vec<String> = on_node
            .named_children()
            .map(|n| n.text().into_owned())
            .collect();
        let gb_items: Vec<String> = gb_pos.iter().map(|n| n.text().into_owned()).collect();
        return on_items == gb_items;
    }
    false
}

fn apply_over_to_polars_expr(expr: &Node<'_>, gb_keys: &str) -> String {
    if expr.kind() == "call"
        && let Some(func) = expr.field("function").filter(|f| f.kind() == "attribute")
        && func.field("attribute").is_some_and(|a| a.text() == "alias")
        && let Some(inner) = func.field("object")
        && let Some(args) = expr.field("arguments")
    {
        return format!("{}.over({gb_keys}).alias{}", inner.text(), args.text());
    }
    if matches!(expr.kind().as_ref(), "call" | "attribute" | "identifier") {
        format!("{}.over({gb_keys})", expr.text())
    } else {
        format!("({}).over({gb_keys})", expr.text())
    }
}

pub(super) fn polars_sql_frame_globals(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let call: &Node<'_> = matched;
    if call.kind() != "call" {
        return None;
    }
    let (pos, kw) = call_args(call)?;
    let query_node = pos.first().or_else(|| find_kw(&kw, "query"))?;
    let sql_text = python_string_literal(query_node)?;
    if sql_text.contains("--") || sql_text.contains("/*") {
        return None;
    }
    let tables = extract_sql_table_names(&sql_text);
    if tables.is_empty() {
        return None;
    }
    let entries: Vec<String> = tables.iter().map(|t| format!("\"{t}\": {t}")).collect();
    let args_text = call.field("arguments")?.text();
    let (prefix, _) = split_callee(&call.field("function")?)?;
    let mut edits = Vec::new();
    let ctx_expr = if let Some(mod_name) = prefix {
        format!("{mod_name}.SQLContext")
    } else {
        let root = call.root().root();
        match ensure_from_import(&root, source, "polars", "SQLContext", index) {
            ImportPlan::Conflict => return None,
            ImportPlan::Present => {}
            ImportPlan::Insert(imp) => edits.push(imp),
        }
        "SQLContext".to_owned()
    };
    edits.push(Replacement {
        range: call.range(),
        text: format!(
            "{ctx_expr}(frames={{{}}}).execute{args_text}",
            entries.join(", ")
        ),
    });
    Some(edits)
}

fn extract_sql_table_names(sql: &str) -> Vec<String> {
    let tokens = tokenize_sql(sql);
    let mut ctes = BTreeSet::new();
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].eq_ignore_ascii_case("WITH") {
            let mut j = i + 1;
            while j + 1 < tokens.len() {
                if tokens[j + 1].eq_ignore_ascii_case("AS") && is_valid_py_ident(&tokens[j]) {
                    ctes.insert(tokens[j].to_ascii_lowercase());
                }
                if tokens[j].eq_ignore_ascii_case("SELECT") {
                    break;
                }
                j += 1;
            }
        }
        i += 1;
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for pair in tokens.windows(2) {
        if (pair[0].eq_ignore_ascii_case("FROM") || pair[0].eq_ignore_ascii_case("JOIN"))
            && is_valid_py_ident(&pair[1])
            && !is_sql_keyword(&pair[1])
            && !ctes.contains(&pair[1].to_ascii_lowercase())
            && seen.insert(pair[1].clone())
        {
            out.push(pair[1].clone());
        }
    }
    out
}

fn tokenize_sql(sql: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    for ch in sql.chars() {
        if ch == '\'' {
            in_single = !in_single;
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            continue;
        }
        if in_single {
            continue;
        }
        if ch.is_ascii_alphanumeric() || ch == '_' {
            cur.push(ch);
        } else {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            if ch == '(' {
                out.push("(".to_owned());
            }
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn is_sql_keyword(s: &str) -> bool {
    matches!(
        s.to_ascii_uppercase().as_str(),
        "SELECT" | "WHERE" | "LATERAL" | "UNNEST" | "VALUES" | "TABLE"
    )
}

pub(super) fn polars_row_iteration(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    _source: &str,
) -> Option<Vec<Replacement>> {
    let sum_call: &Node<'_> = matched;
    if sum_call.kind() != "call" {
        return None;
    }
    let args = sum_call.field("arguments")?;
    let gen_expr = if args.kind() == "generator_expression" {
        args
    } else {
        let (pos, kw) = call_args(sum_call)?;
        if !kw.is_empty() || pos.len() != 1 || pos[0].kind() != "generator_expression" {
            return None;
        }
        pos[0].clone()
    };
    let (row_var, iter_call) = extract_loop_var_and_iter(&gen_expr)?;
    if iter_call.kind() != "call" {
        return None;
    }
    let (Some(df_text), attr) = split_callee(&iter_call.field("function")?)? else {
        return None;
    };
    if attr != "iter_rows" {
        return None;
    }
    let (iter_pos, iter_kw) = call_args(&iter_call)?;
    let named = iter_pos.first().is_some_and(|n| n.text() == "True")
        || find_kw(&iter_kw, "named").is_some_and(|n| n.text() == "True");
    let body = gen_expr.field("body")?;
    if body.kind() != "subscript" || body.field("value")?.text() != row_var {
        return None;
    }
    let sub = body.field("subscript")?;
    let replacement = if named {
        python_string_literal(&sub)?;
        format!("{df_text}[{}].sum()", sub.text())
    } else {
        if sub.kind() != "integer" {
            return None;
        }
        format!("{df_text}.to_series({}).sum()", sub.text())
    };
    Some(vec![Replacement {
        range: sum_call.range(),
        text: replacement,
    }])
}

pub(super) fn scipy_legacy_interpolate(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let call: &Node<'_> = matched;
    if call.kind() != "call" {
        return None;
    }
    let (prefix, func_name) = split_callee(&call.field("function")?)?;
    match func_name.as_str() {
        "interp1d" => rewrite_interp1d(call, prefix.as_deref(), source, index),
        "UnivariateSpline" => {
            rewrite_univariate_spline(call, prefix.as_deref(), "make_splrep", source, index)
        }
        "InterpolatedUnivariateSpline" => {
            rewrite_univariate_spline(call, prefix.as_deref(), "make_interp_spline", source, index)
        }
        "splev" | "splint" | "sproot" | "splder" | "splantider" => {
            rewrite_nested_spl_consumer(call, &func_name, prefix.as_deref(), source, index)
        }
        "splrep" => rewrite_paired_splrep(call, prefix.as_deref(), source, index)
            .or_else(|| rewrite_inline_splrep(call, prefix.as_deref(), source, index)),
        "Rbf" => rewrite_rbf(call, prefix.as_deref(), source, index),
        _ => None,
    }
}

fn qualify_scipy_symbol(
    root: &Node<'_>,
    source: &str,
    prefix: Option<&str>,
    module: &str,
    symbol: &str,
    index: &FileIndex<'_>,
    edits: &mut Vec<Replacement>,
) -> Option<String> {
    if let Some(p) = prefix {
        return Some(format!("{p}.{symbol}"));
    }
    match ensure_from_import(root, source, module, symbol, index) {
        ImportPlan::Conflict => return None,
        ImportPlan::Present => {}
        ImportPlan::Insert(imp) => edits.push(imp),
    }
    Some(symbol.to_owned())
}

fn rewrite_interp1d(
    call: &Node<'_>,
    prefix: Option<&str>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let (pos, kw) = call_args(call)?;
    if pos.len() < 2 || pos.len() > 3 {
        return None;
    }
    for (k, _) in &kw {
        if !matches!(k.as_str(), "kind" | "axis") {
            return None;
        }
    }
    let kind_node = pos.get(2).or_else(|| find_kw(&kw, "kind"));
    let k_val = match kind_node {
        None => "1".to_owned(),
        Some(node) => {
            if let Some(s) = python_string_literal(node) {
                match s.as_str() {
                    "linear" | "slinear" => "1".to_owned(),
                    "quadratic" => "2".to_owned(),
                    "cubic" => "3".to_owned(),
                    _ => return None,
                }
            } else if node.kind() == "integer"
                && matches!(node.text().as_ref(), "1" | "2" | "3" | "5")
            {
                node.text().into_owned()
            } else {
                return None;
            }
        }
    };
    let axis_val = find_kw(&kw, "axis").map_or_else(|| "-1".to_owned(), |n| n.text().into_owned());
    let mut edits = Vec::new();
    let root = call.root().root();
    let callee = qualify_scipy_symbol(
        &root,
        source,
        prefix,
        "scipy.interpolate",
        "make_interp_spline",
        index,
        &mut edits,
    )?;
    edits.push(Replacement {
        range: call.range(),
        text: format!(
            "{callee}({}, {}, k={k_val}, axis={axis_val})",
            pos[0].text(),
            pos[1].text()
        ),
    });
    Some(edits)
}

fn rewrite_univariate_spline(
    call: &Node<'_>,
    prefix: Option<&str>,
    target: &str,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let (pos, kw) = call_args(call)?;
    if pos.len() != 2 {
        return None;
    }
    let parent = call.parent()?;
    if parent.kind() != "call" || parent.field("function")?.range() != call.range() {
        return None;
    }
    if target == "make_splrep" && find_kw(&kw, "s")?.kind() == "none" {
        return None;
    }
    let allowed: &[&str] = if target == "make_splrep" {
        &["w", "k", "s"]
    } else {
        &["k"]
    };
    if kw.iter().any(|(k, _)| !allowed.contains(&k.as_str())) {
        return None;
    }
    let mut edits = Vec::new();
    let root = call.root().root();
    let callee = qualify_scipy_symbol(
        &root,
        source,
        prefix,
        "scipy.interpolate",
        target,
        index,
        &mut edits,
    )?;
    let kw_str = format_kwargs(&kw);
    edits.push(Replacement {
        range: call.range(),
        text: format!("{callee}({}, {}{kw_str})", pos[0].text(), pos[1].text()),
    });
    Some(edits)
}

fn build_make_splrep_expr(
    splrep_call: &Node<'_>,
    source: &str,
    index: &FileIndex<'_>,
    edits: &mut Vec<Replacement>,
) -> Option<String> {
    let (prefix, name) = split_callee(&splrep_call.field("function")?)?;
    if name != "splrep" {
        return None;
    }
    let (pos, kw) = call_args(splrep_call)?;
    if pos.len() != 2
        || kw
            .iter()
            .any(|(k, _)| !matches!(k.as_str(), "w" | "k" | "s"))
    {
        return None;
    }
    let root = splrep_call.root().root();
    let callee = qualify_scipy_symbol(
        &root,
        source,
        prefix.as_deref(),
        "scipy.interpolate",
        "make_splrep",
        index,
        edits,
    )?;
    let kw_str = format_kwargs(&kw);
    Some(format!(
        "{callee}({}, {}{kw_str})",
        pos[0].text(),
        pos[1].text()
    ))
}

fn format_bspline_consumer(
    consumer: &Node<'_>,
    func_name: &str,
    bspl_expr: &str,
    prefix: Option<&str>,
    source: &str,
    index: &FileIndex<'_>,
    edits: &mut Vec<Replacement>,
) -> Option<String> {
    let (pos, kw) = call_args(consumer)?;
    match func_name {
        "splev" => {
            if pos.len() < 2 || pos.len() > 3 || kw.iter().any(|(k, _)| k != "der") {
                return None;
            }
            let der = pos.get(2).or_else(|| find_kw(&kw, "der"));
            match der {
                Some(d) => Some(format!("{bspl_expr}({}, nu={})", pos[0].text(), d.text())),
                None => Some(format!("{bspl_expr}({})", pos[0].text())),
            }
        }
        "splint" => {
            if pos.len() != 3 || !kw.is_empty() {
                return None;
            }
            Some(format!(
                "{bspl_expr}.integrate({}, {})",
                pos[0].text(),
                pos[1].text()
            ))
        }
        "sproot" => {
            if pos.len() != 1 || !kw.is_empty() {
                return None;
            }
            let root = consumer.root().root();
            let ppoly = qualify_scipy_symbol(
                &root,
                source,
                prefix,
                "scipy.interpolate",
                "PPoly",
                index,
                edits,
            )?;
            Some(format!("{ppoly}.from_spline({bspl_expr}).roots()"))
        }
        "splder" | "splantider" => {
            if pos.is_empty() || pos.len() > 2 || kw.iter().any(|(k, _)| k != "n") {
                return None;
            }
            let method = if func_name == "splder" {
                "derivative"
            } else {
                "antiderivative"
            };
            let n_node = pos.get(1).or_else(|| find_kw(&kw, "n"));
            match n_node {
                Some(n) => Some(format!("{bspl_expr}.{method}({})", n.text())),
                None => Some(format!("{bspl_expr}.{method}()")),
            }
        }
        _ => None,
    }
}

fn rewrite_nested_spl_consumer(
    call: &Node<'_>,
    func_name: &str,
    prefix: Option<&str>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let (pos, _) = call_args(call)?;
    let tck_idx = match func_name {
        "splev" => 1,
        "splint" => 2,
        "sproot" | "splder" | "splantider" => 0,
        _ => return None,
    };
    let tck_node = pos.get(tck_idx)?;
    if tck_node.kind() != "call" {
        return None;
    }
    let mut edits = Vec::new();
    let bspl = build_make_splrep_expr(tck_node, source, index, &mut edits)?;
    let replaced =
        format_bspline_consumer(call, func_name, &bspl, prefix, source, index, &mut edits)?;
    edits.push(Replacement {
        range: call.range(),
        text: replaced,
    });
    dedup_replacements(edits)
}

fn rewrite_inline_splrep(
    call: &Node<'_>,
    _prefix: Option<&str>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let args_list = call.parent().filter(|p| p.kind() == "argument_list")?;
    let outer = args_list.parent().filter(|p| p.kind() == "call")?;
    let (c_prefix, c_name) = split_callee(&outer.field("function")?)?;
    if !matches!(
        c_name.as_str(),
        "splev" | "splint" | "sproot" | "splder" | "splantider"
    ) {
        return None;
    }
    rewrite_nested_spl_consumer(&outer, &c_name, c_prefix.as_deref(), source, index)
}

fn rewrite_rbf(
    call: &Node<'_>,
    prefix: Option<&str>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let (pos, kw) = call_args(call)?;
    if pos.len() != 2 || !kw.is_empty() {
        return None;
    }
    let mut edits = Vec::new();
    let root = call.root().root();
    let rbf = qualify_scipy_symbol(
        &root,
        source,
        prefix,
        "scipy.interpolate",
        "RBFInterpolator",
        index,
        &mut edits,
    )?;
    edits.push(Replacement {
        range: call.range(),
        text: format!("{rbf}({}[:, None], {})", pos[0].text(), pos[1].text()),
    });
    Some(edits)
}

fn rewrite_paired_splrep(
    call: &Node<'_>,
    _prefix: Option<&str>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let assign = call.parent().filter(|p| p.kind() == "assignment")?;
    if assign.field("right")?.range() != call.range() {
        return None;
    }
    let lhs = assign.field("left").filter(|l| l.kind() == "identifier")?;
    let tck_var = lhs.text().into_owned();
    let scope = enclosing_def_or_class(call).unwrap_or_else(|| call.root().root());
    scope_allows_rewrite(&scope)?;
    let mut edits = Vec::new();
    let bspl_expr = build_make_splrep_expr(call, source, index, &mut edits)?;
    edits.push(Replacement {
        range: call.range(),
        text: bspl_expr,
    });
    let mut consumer_count = 0usize;
    for node in scope.dfs() {
        if !is_identifier_use(&node, &tck_var) || node.range() == lhs.range() {
            continue;
        }
        if node.range().start < assign.range().end {
            return None;
        }
        let args_list = node.parent().filter(|p| p.kind() == "argument_list")?;
        let consumer = args_list.parent().filter(|p| p.kind() == "call")?;
        let (c_prefix, c_name) = split_callee(&consumer.field("function")?)?;
        let tck_idx = match c_name.as_str() {
            "splev" => 1,
            "splint" => 2,
            "sproot" | "splder" | "splantider" => 0,
            _ => return None,
        };
        let (c_pos, _) = call_args(&consumer)?;
        if c_pos.get(tck_idx).is_none_or(|n| n.range() != node.range()) {
            return None;
        }
        let replaced = format_bspline_consumer(
            &consumer,
            &c_name,
            &tck_var,
            c_prefix.as_deref(),
            source,
            index,
            &mut edits,
        )?;
        edits.push(Replacement {
            range: consumer.range(),
            text: replaced,
        });
        consumer_count += 1;
    }
    if consumer_count == 0 {
        return None;
    }
    dedup_replacements(edits)
}

pub(super) fn scipy_legacy_odeint(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let call: &Node<'_> = matched;
    if call.kind() != "call" {
        return None;
    }
    let (prefix, func_name) = split_callee(&call.field("function")?)?;
    if func_name != "odeint" {
        return None;
    }
    let (pos, kw) = call_args(call)?;
    if pos.len() != 3 {
        return None;
    }
    for (k, _) in &kw {
        if !matches!(k.as_str(), "args" | "tfirst" | "rtol" | "atol") {
            return None;
        }
    }
    if !matches!(pos[0].kind().as_ref(), "identifier" | "attribute") {
        return None;
    }
    let func_expr = pos[0].text();
    let y0_expr = pos[1].text();
    let t_expr = pos[2].text();
    let tfirst = find_kw(&kw, "tfirst").is_some_and(|n| n.text() == "True");
    let has_args = find_kw(&kw, "args").is_some();
    let fun_arg = if tfirst {
        func_expr.into_owned()
    } else if has_args {
        format!("lambda _t, _y, *_a: {func_expr}(_y, _t, *_a)")
    } else {
        format!("lambda _t, _y: {func_expr}(_y, _t)")
    };
    let np_alias = module_alias(index, "numpy", "np");
    let mut extra_kw = Vec::new();
    for (k, v) in &kw {
        if k != "tfirst" {
            extra_kw.push(format!(", {k}={}", v.text()));
        }
    }
    let mut edits = Vec::new();
    let root = call.root().root();
    let callee = qualify_scipy_symbol(
        &root,
        source,
        prefix.as_deref(),
        "scipy.integrate",
        "solve_ivp",
        index,
        &mut edits,
    )?;
    edits.push(Replacement {
        range: call.range(),
        text: format!(
            "{callee}({fun_arg}, ({t_expr}[0], {t_expr}[-1]), {np_alias}.atleast_1d({y0_expr}), t_eval={t_expr}{}).y.T",
            extra_kw.join("")
        ),
    });
    Some(edits)
}

pub(super) fn scipy_legacy_optimize(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let call: &Node<'_> = matched;
    if call.kind() != "call" {
        return None;
    }
    let (prefix, func_name) = split_callee(&call.field("function")?)?;
    let (target_fn, method) = match func_name.as_str() {
        "fmin" => ("minimize", Some("Nelder-Mead")),
        "fmin_powell" => ("minimize", Some("Powell")),
        "fmin_cg" => ("minimize", Some("CG")),
        "fmin_bfgs" => ("minimize", Some("BFGS")),
        "fmin_l_bfgs_b" => ("minimize", Some("L-BFGS-B")),
        "fmin_ncg" => ("minimize", Some("Newton-CG")),
        "fmin_slsqp" => ("minimize", Some("SLSQP")),
        "fminbound" => ("minimize_scalar", Some("bounded")),
        "brent" => ("minimize_scalar", Some("brent")),
        "golden" => ("minimize_scalar", Some("golden")),
        "leastsq" => ("least_squares", None),
        "fsolve" => ("root", None),
        "broyden1" => ("root", Some("broyden1")),
        "broyden2" => ("root", Some("broyden2")),
        "newton_krylov" => ("root", Some("krylov")),
        "anderson" => ("root", Some("anderson")),
        "excitingmixing" => ("root", Some("excitingmixing")),
        "linearmixing" => ("root", Some("linearmixing")),
        "diagbroyden" => ("root", Some("diagbroyden")),
        _ => return None,
    };
    let (pos, kw) = call_args(call)?;
    if matches!(func_name.as_str(), "leastsq" | "fmin_l_bfgs_b")
        && call.parent()?.kind() != "expression_statement"
    {
        return None;
    }
    if func_name == "fmin_l_bfgs_b"
        && find_kw(&kw, "approx_grad").is_none_or(|v| v.kind() != "true")
        && find_kw(&kw, "fprime").is_none_or(|v| v.kind() == "none")
    {
        return None;
    }
    let arg_str = build_optimize_args(&func_name, target_fn, method, &pos, &kw)?;
    let mut edits = Vec::new();
    let root = call.root().root();
    let callee = qualify_scipy_symbol(
        &root,
        source,
        prefix.as_deref(),
        "scipy.optimize",
        target_fn,
        index,
        &mut edits,
    )?;
    edits.push(Replacement {
        range: call.range(),
        text: format!("{callee}({arg_str}).x"),
    });
    Some(edits)
}

fn build_optimize_args(
    func_name: &str,
    target_fn: &str,
    method: Option<&str>,
    pos: &[Node<'_>],
    kw: &[(String, Node<'_>)],
) -> Option<String> {
    let mut parts = Vec::new();
    match target_fn {
        "minimize" => {
            if func_name == "fmin_ncg" {
                if pos.len() != 3 {
                    return None;
                }
                parts.push(pos[0].text().into_owned());
                parts.push(pos[1].text().into_owned());
                parts.push(format!("jac={}", pos[2].text()));
            } else {
                if pos.len() != 2 {
                    return None;
                }
                parts.push(pos[0].text().into_owned());
                parts.push(pos[1].text().into_owned());
            }
            for (k, v) in kw {
                match k.as_str() {
                    "args" | "tol" | "callback" => parts.push(format!("{k}={}", v.text())),
                    "fprime" => parts.push(format!("jac={}", v.text())),
                    "approx_grad" | "iprint" if func_name == "fmin_l_bfgs_b" => {}
                    _ => return None,
                }
            }
        }
        "least_squares" => {
            if pos.len() != 2 {
                return None;
            }
            parts.push(pos[0].text().into_owned());
            parts.push(pos[1].text().into_owned());
            for (k, v) in kw {
                match k.as_str() {
                    "args" => parts.push(format!("args={}", v.text())),
                    "Dfun" => parts.push(format!("jac={}", v.text())),
                    _ => return None,
                }
            }
        }
        "minimize_scalar" => {
            if func_name == "fminbound" {
                if pos.len() != 3 {
                    return None;
                }
                parts.push(pos[0].text().into_owned());
                parts.push(format!("bounds=({}, {})", pos[1].text(), pos[2].text()));
            } else {
                if pos.len() != 1 {
                    return None;
                }
                parts.push(pos[0].text().into_owned());
            }
            for (k, v) in kw {
                match k.as_str() {
                    "args" | "tol" => parts.push(format!("{k}={}", v.text())),
                    "brack" => parts.push(format!("bracket={}", v.text())),
                    _ => return None,
                }
            }
        }
        "root" => {
            if pos.len() != 2 {
                return None;
            }
            parts.push(pos[0].text().into_owned());
            parts.push(pos[1].text().into_owned());
            for (k, v) in kw {
                match k.as_str() {
                    "args" => parts.push(format!("args={}", v.text())),
                    "fprime" => parts.push(format!("jac={}", v.text())),
                    _ => return None,
                }
            }
        }
        _ => return None,
    }
    if let Some(m) = method {
        parts.push(format!("method=\"{m}\""));
    }
    Some(parts.join(", "))
}

pub(super) fn scipy_solve_in_loop(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let call: &Node<'_> = matched;
    if call.kind() != "call" {
        return None;
    }
    let (prefix, func_name) = split_callee(&call.field("function")?)?;
    if !matches!(func_name.as_str(), "spsolve" | "solve") {
        return None;
    }
    let (pos, kw) = call_args(call)?;
    if pos.len() != 2 || !kw.is_empty() {
        return None;
    }
    let mat_text = pos[0].text().into_owned();
    let rhs_text = pos[1].text().into_owned();
    let scope = enclosing_def_or_class(call).unwrap_or_else(|| call.root().root());
    scope_allows_rewrite(&scope)?;
    let loop_node = call
        .ancestors()
        .take_while(|a| a.range() != scope.range())
        .filter(|a| {
            matches!(
                a.kind().as_ref(),
                "for_statement" | "while_statement" | "list_comprehension" | "generator_expression"
            )
        })
        .last()?;
    if pos[0].kind() != "identifier" || count_identifier_uses(&loop_node, &mat_text) != 1 {
        return None;
    }
    let hoist_stmt = statement_around(loop_node)?;
    let indent = indent_of(source, &hoist_stmt)?;
    let lu_var = fresh_name(index, "lu");
    let mut edits = Vec::new();
    if func_name == "spsolve" {
        let root = call.root().root();
        let splu_callee = qualify_scipy_symbol(
            &root,
            source,
            prefix.as_deref(),
            "scipy.sparse.linalg",
            "splu",
            index,
            &mut edits,
        )?;
        edits.push(Replacement {
            range: hoist_stmt.range().start..hoist_stmt.range().start,
            text: format!("{lu_var} = {splu_callee}({mat_text}.tocsc())\n{indent}"),
        });
        edits.push(Replacement {
            range: call.range(),
            text: format!("{lu_var}.solve({rhs_text})"),
        });
    } else {
        let mod_prefix = prefix?;
        edits.push(Replacement {
            range: hoist_stmt.range().start..hoist_stmt.range().start,
            text: format!("{lu_var} = {mod_prefix}.lu_factor({mat_text})\n{indent}"),
        });
        edits.push(Replacement {
            range: call.range(),
            text: format!("{mod_prefix}.lu_solve({lu_var}, {rhs_text})"),
        });
    }
    Some(edits)
}

pub(super) fn scipy_stats_in_column_loop(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let call: &Node<'_> = matched;
    if call.kind() != "call" {
        return None;
    }
    let (_, func_name) = split_callee(&call.field("function")?)?;
    let loop_node = call.ancestors().find(|a| {
        matches!(
            a.kind().as_ref(),
            "for_statement"
                | "list_comprehension"
                | "dictionary_comprehension"
                | "generator_expression"
        )
    })?;
    let (col_var, iter_expr) = extract_loop_var_and_iter(&loop_node)?;
    let (outer_expr, field_suffix) = extract_stats_result_access(call);
    if matches!(func_name.as_str(), "pearsonr" | "spearmanr" | "kendalltau") {
        return stats_corr_in_loop(
            call,
            &func_name,
            &outer_expr,
            field_suffix.as_deref(),
            &loop_node,
            &col_var,
            &iter_expr,
        );
    }
    stats_axis_in_loop(
        call,
        &outer_expr,
        field_suffix.as_deref(),
        &loop_node,
        &col_var,
        &iter_expr,
        source,
    )
}

fn extract_stats_result_access<'t>(call: &Node<'t>) -> (Node<'t>, Option<String>) {
    if let Some(parent) = call.parent() {
        if parent.kind() == "attribute"
            && parent
                .field("object")
                .is_some_and(|o| o.range() == call.range())
            && let Some(attr) = parent.field("attribute")
        {
            return (parent, Some(format!(".{}", attr.text())));
        }
        if parent.kind() == "subscript"
            && parent
                .field("value")
                .is_some_and(|v| v.range() == call.range())
            && let Some(sub) = parent.field("subscript")
        {
            return (parent, Some(format!("[{}]", sub.text())));
        }
    }
    (call.clone(), None)
}

fn stats_corr_in_loop(
    call: &Node<'_>,
    func_name: &str,
    outer_expr: &Node<'_>,
    field_suffix: Option<&str>,
    loop_node: &Node<'_>,
    col_var: &str,
    iter_expr: &Node<'_>,
) -> Option<Vec<Replacement>> {
    let (pos, kw) = call_args(call)?;
    if !kw.is_empty() || pos.len() != 2 {
        return None;
    }
    let first = &pos[0];
    let y_expr = &pos[1];
    if count_identifier_uses(y_expr, col_var) > 0 || first.kind() != "subscript" {
        return None;
    }
    let subs: Vec<Node<'_>> = first.field_children("subscript").collect();
    let container = first.field("value")?.text();
    let is_stat = matches!(field_suffix, Some(".statistic" | "[0]" | ".correlation"));
    if subs.len() == 1 && subs[0].text() == col_var && is_stat {
        let method = match func_name {
            "pearsonr" => "pearson",
            "spearmanr" => "spearman",
            "kendalltau" => "kendall",
            _ => return None,
        };
        let iter_text = iter_expr.text();
        let series_expr = format!(
            "{container}[{iter_text}].corrwith({}, method=\"{method}\")",
            y_expr.text()
        );
        return wrap_stats_corrwith_loop(loop_node, outer_expr, col_var, &series_expr);
    }
    if subs.len() == 2
        && subs[0].text() == ":"
        && subs[1].text() == col_var
        && func_name == "pearsonr"
    {
        if !is_column_range(iter_expr, &container) {
            return None;
        }
        let fn_text = call.field("function")?.text();
        let suffix = field_suffix.unwrap_or("");
        let vec_expr = format!(
            "{fn_text}({container}, {}[:, None], axis=0){suffix}",
            y_expr.text()
        );
        let repl = rewrite_loop_container(loop_node, outer_expr, col_var, &vec_expr)?;
        return Some(vec![repl]);
    }
    None
}

fn wrap_stats_corrwith_loop(
    loop_node: &Node<'_>,
    outer_expr: &Node<'_>,
    col_var: &str,
    series_expr: &str,
) -> Option<Vec<Replacement>> {
    match loop_node.kind().as_ref() {
        "dictionary_comprehension" => {
            let body = loop_node.field("body")?;
            if body.kind() != "pair"
                || body.field("key")?.text() != col_var
                || body.field("value")?.range() != outer_expr.range()
            {
                return None;
            }
            Some(vec![Replacement {
                range: loop_node.range(),
                text: format!("{series_expr}.to_dict()"),
            }])
        }
        "list_comprehension" => {
            if loop_node.field("body")?.range() != outer_expr.range() {
                return None;
            }
            Some(vec![Replacement {
                range: loop_node.range(),
                text: format!("{series_expr}.tolist()"),
            }])
        }
        "for_statement" => {
            let stmt = single_body_stmt(&loop_node.field("body")?)?;
            let assign = stmt
                .named_children()
                .next()
                .filter(|n| stmt.kind() == "expression_statement" && n.kind() == "assignment")?;
            let lhs = assign.field("left")?;
            if assign.field("right")?.range() != outer_expr.range()
                || lhs.kind() != "subscript"
                || lhs.field("subscript")?.text() != col_var
            {
                return None;
            }
            let target = lhs.field("value")?.text();
            Some(vec![Replacement {
                range: loop_node.range(),
                text: format!("{target}.update({series_expr}.to_dict())"),
            }])
        }
        _ => None,
    }
}

fn stats_axis_in_loop(
    call: &Node<'_>,
    outer_expr: &Node<'_>,
    field_suffix: Option<&str>,
    loop_node: &Node<'_>,
    col_var: &str,
    iter_expr: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let (_, kw) = call_args(call)?;
    if find_kw(&kw, "axis").is_some() {
        return None;
    }
    let iter_text = iter_expr.text().into_owned();
    let mut sub_edits = Vec::new();
    let mut is_col_names = false;
    for node in call.dfs() {
        if node.kind() != "subscript" {
            continue;
        }
        let subs: Vec<Node<'_>> = node.field_children("subscript").collect();
        let val = node.field("value")?.text();
        if subs.len() == 1 && subs[0].text() == col_var {
            is_col_names = true;
            sub_edits.push((node.range(), format!("{val}[{iter_text}]")));
        } else if subs.len() == 2 && subs[0].text() == ":" && subs[1].text() == col_var {
            if !is_column_range(iter_expr, &val) {
                return None;
            }
            sub_edits.push((node.range(), val.into_owned()));
        }
    }
    if sub_edits.is_empty() || count_identifier_uses(call, col_var) != sub_edits.len() {
        return None;
    }
    let adjusted = rewrite_call_with_axis(call, source, "0", sub_edits)?;
    let suffix = field_suffix.unwrap_or("");
    let vec_expr = format!("{adjusted}{suffix}");
    if loop_node.kind() == "dictionary_comprehension" && is_col_names {
        let body = loop_node.field("body")?;
        if body.kind() == "pair"
            && body.field("key")?.text() == col_var
            && body.field("value")?.range() == outer_expr.range()
        {
            return Some(vec![Replacement {
                range: loop_node.range(),
                text: format!("dict(zip({iter_text}, {vec_expr}))"),
            }]);
        }
    }
    if loop_node.kind() == "for_statement" && is_col_names {
        let stmt = single_body_stmt(&loop_node.field("body")?)?;
        let assign = stmt
            .named_children()
            .next()
            .filter(|n| stmt.kind() == "expression_statement" && n.kind() == "assignment")?;
        let lhs = assign.field("left")?;
        if assign.field("right")?.range() == outer_expr.range()
            && lhs.kind() == "subscript"
            && lhs.field("subscript")?.text() == col_var
        {
            let target = lhs.field("value")?.text();
            return Some(vec![Replacement {
                range: loop_node.range(),
                text: format!("{target}.update(dict(zip({iter_text}, {vec_expr})))"),
            }]);
        }
    }
    let repl = rewrite_loop_container(loop_node, outer_expr, col_var, &vec_expr)?;
    Some(vec![repl])
}

pub(super) fn numpy_slice_fill_searchsorted(
    matched: &Node<'_>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    if matched.kind() != "for_statement" {
        return None;
    }
    let indent = indent_of(source, matched)?;
    let left = matched.field("left")?;
    let right = matched.field("right").filter(|r| r.kind() == "call")?;
    if leaf_name(&right.field("function")?).as_deref() != Some("zip") {
        return None;
    }
    let left_vars: Vec<Node<'_>> = non_comment_children(&left);
    let [start_var, val_var] = left_vars.as_slice() else {
        return None;
    };
    let (zip_pos, _) = split_call_args(&right)?;
    let [starts_arg, vals_arg] = zip_pos.as_slice() else {
        return None;
    };
    let sequence = |node: &Node<'_>| matches!(node.kind().as_ref(), "tuple" | "list");
    if !sequence(starts_arg) || !sequence(vals_arg) {
        return None;
    }
    let starts = non_comment_children(starts_arg);
    let values = non_comment_children(vals_arg);
    if starts.len() != values.len() || values.iter().any(|v| v.kind() == "list_splat") {
        return None;
    }
    let mut previous = 0;
    for start in starts {
        let offset = start.text().parse::<usize>().ok()?;
        if offset < previous {
            return None;
        }
        previous = offset;
    }
    let body = matched.field("body")?;
    let body_stmts = non_comment_children(&body);
    let [stmt] = body_stmts.as_slice() else {
        return None;
    };
    let assign = stmt
        .named_children()
        .next()
        .filter(|n| n.kind() == "assignment")?;
    let lhs = assign.field("left").filter(|l| l.kind() == "subscript")?;
    let out_name = lhs.field("value")?.text().into_owned();
    let slice = lhs.field("subscript")?;
    if slice.text() != format!("{}:", start_var.text()) {
        return None;
    }
    let np = module_alias(index, "numpy", "np");
    let order = fresh_name(index, "order");
    let starts_ord = fresh_name(index, "starts_ord");
    let vals_ord = fresh_name(index, "vals_ord");
    let idx = fresh_name(index, "idx");
    let mask = fresh_name(index, "mask");
    let rhs = assign.field("right")?;
    let vals_expr = if rhs.kind() == "identifier" && rhs.text() == val_var.text() {
        format!("{np}.asarray({})", vals_arg.text())
    } else if rhs.kind() == "subscript"
        && rhs
            .field("subscript")
            .is_some_and(|s| s.text() == val_var.text())
    {
        let arr = rhs.field("value")?;
        format!(
            "{np}.asarray({})[{np}.asarray({})]",
            arr.text(),
            vals_arg.text()
        )
    } else {
        return None;
    };
    let starts_txt = starts_arg.text();
    let lines = [
        format!("{order} = {np}.argsort({starts_txt}, kind=\"stable\")"),
        format!("{indent}{starts_ord} = {np}.asarray({starts_txt})[{order}]"),
        format!("{indent}{vals_ord} = {vals_expr}[{order}]"),
        format!(
            "{indent}{idx} = {np}.searchsorted({starts_ord}, {np}.arange({out_name}.size), side=\"right\") - 1"
        ),
        format!("{indent}{mask} = {idx} >= 0"),
        format!("{indent}{out_name}[{mask}] = {vals_ord}[{idx}[{mask}]]"),
    ];
    Some(vec![Replacement {
        range: matched.range(),
        text: lines.join("\n"),
    }])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::parse;
    use crate::text_edit::splice;

    fn apply_edits(source: &str, edits: &[Replacement]) -> String {
        let mut sorted: Vec<&Replacement> = edits.iter().collect();
        sorted.sort_by_key(|edit| (edit.range.start, edit.range.end));
        splice(source, &sorted)
    }

    #[test]
    fn slice_fill_avoids_clobbering_locals_and_uses_numpy_alias() {
        let src = "import numpy as np\n\ndef f(out, starts, vals, idx, order):\n    for start, val in zip([1, 3], [4, 7]):\n        out[start:] = val\n    return idx, order\n";
        let root = parse(src);
        let index = FileIndex::new(&root);
        let for_stmt = root
            .root()
            .dfs()
            .find(|n| n.kind() == "for_statement")
            .expect("for statement");
        let edits = numpy_slice_fill_searchsorted(&for_stmt, src, &index).expect("edits");
        let out = apply_edits(src, &edits);
        assert!(
            out.contains("order_2 = np.argsort([1, 3], kind=\"stable\")"),
            "{out}"
        );
        assert!(
            out.contains(
                "idx_2 = np.searchsorted(starts_ord, np.arange(out.size), side=\"right\") - 1"
            ),
            "{out}"
        );
        assert!(
            out.contains("mask = idx_2 >= 0\n    out[mask] = vals_ord[idx_2[mask]]"),
            "{out}"
        );
        assert!(out.ends_with("    return idx, order\n"), "{out}");

        let aliased = "import numpy as npy\n\ndef f(out, starts, vals):\n    for start, val in zip([1, 3], [4, 7]):\n        out[start:] = val\n";
        let root = parse(aliased);
        let index = FileIndex::new(&root);
        let for_stmt = root
            .root()
            .dfs()
            .find(|n| n.kind() == "for_statement")
            .expect("for statement");
        let edits = numpy_slice_fill_searchsorted(&for_stmt, aliased, &index).expect("edits");
        let out = apply_edits(aliased, &edits);
        assert!(
            out.contains("order = npy.argsort([1, 3], kind=\"stable\")"),
            "{out}"
        );
        assert!(
            out.contains(
                "idx = npy.searchsorted(starts_ord, npy.arange(out.size), side=\"right\") - 1"
            ),
            "{out}"
        );
    }

    #[test]
    fn polars_groupby_join_over_rejects_nonliteral_and_non_left_inner_how() {
        let cases = [
            (
                "df.join(df.group_by(\"g\").agg(pl.col(\"x\").sum().alias(\"s\")), on=\"g\", how=how)",
                false,
            ),
            (
                "df.join(df.group_by(\"g\").agg(pl.col(\"x\").sum().alias(\"s\")), \"g\", how_var)",
                false,
            ),
            (
                "df.join(df.group_by(\"g\").agg(pl.col(\"x\").sum().alias(\"s\")), on=\"g\", how=\"semi\")",
                false,
            ),
            (
                "df.join(df.group_by(\"g\").agg(pl.col(\"x\").sum().alias(\"s\")), on=\"g\", how=\"left\")",
                true,
            ),
            (
                "df.join(df.group_by(\"g\").agg(pl.col(\"x\").sum().alias(\"s\")), on=\"g\")",
                true,
            ),
        ];
        for (src, expect_fix) in cases {
            let root = parse(src);
            let call = root
                .root()
                .dfs()
                .find(|n| n.kind() == "call")
                .expect("join call");
            let matched = NodeMatch::from(call);
            let result = polars_groupby_join_over(&matched, src);
            assert_eq!(result.is_some(), expect_fix, "unexpected result for: {src}");
        }
    }

    #[test]
    fn axis_reduce_loop_requires_matching_array_column_bound() {
        let enum_src = "import numpy as np\n\ndef f(A, cols):\n    out = np.zeros(len(cols))\n    for j, _ in enumerate(cols):\n        out[j] = np.mean(A[:, j])\n    return out\n";
        let root = parse(enum_src);
        let call = root
            .root()
            .dfs()
            .find(|n| n.kind() == "call" && n.text().starts_with("np.mean"))
            .expect("mean call");
        assert!(numpy_axis_reduce_loop(&NodeMatch::from(call), enum_src).is_none());

        let mismatch_src = "import numpy as np\n\ndef f(A, B):\n    return [np.mean(A[:, j]) for j in range(B.shape[1])]\n";
        let root = parse(mismatch_src);
        let call = root
            .root()
            .dfs()
            .find(|n| n.kind() == "call" && n.text().starts_with("np.mean"))
            .expect("mean call");
        assert!(numpy_axis_reduce_loop(&NodeMatch::from(call), mismatch_src).is_none());

        let exact_src = "import numpy as np\n\ndef f(A):\n    out = np.zeros(A.shape[1])\n    for j in range(A.shape[1]):\n        out[j] = np.mean(A[:, j])\n    return out\n";
        let root = parse(exact_src);
        let call = root
            .root()
            .dfs()
            .find(|n| n.kind() == "call" && n.text().starts_with("np.mean"))
            .expect("mean call");
        let edits = numpy_axis_reduce_loop(&NodeMatch::from(call), exact_src).expect("edits");
        let out = apply_edits(exact_src, &edits);
        assert!(out.contains("out[:] = np.mean(A, axis=0)"), "{out}");

        let norm_src = "import numpy as np\n\ndef f(X, c):\n    out = np.zeros(len(X))\n    for i in range(len(X)):\n        out[i] = np.linalg.norm(X[i] - c)\n    return out\n";
        let root = parse(norm_src);
        let call = root
            .root()
            .dfs()
            .find(|n| n.kind() == "call" && n.text().starts_with("np.linalg.norm"))
            .expect("norm call");
        let edits = numpy_axis_reduce_loop(&NodeMatch::from(call), norm_src).expect("edits");
        let out = apply_edits(norm_src, &edits);
        assert!(
            out.contains("out[:] = np.linalg.norm(X - c, axis=1)"),
            "{out}"
        );
    }
}
