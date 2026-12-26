//! Structural Python autofixes for pandas `DataFrame` and Series rules.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use ast_grep_core::{NodeMatch, tree_sitter::StrDoc};
use ast_grep_language::SupportLang;

use super::call_edit::{insert_kwarg, replace_kwarg_value, target_call};
use super::python_edit::{
    call_args, callee_leaf, count_identifier_uses, dedup_replacements, delete_delimited_span,
    find_binding_in_scope, find_kw, format_pos_and_kwargs, full_stmt_removal_range,
    is_identifier_use, is_non_var_identifier, is_valid_py_ident, leaf_name, line_end_after,
    loop_has_control_escape, module_alias, non_comment_children, replace_literal_ext,
    single_body_stmt, split_callee, substitute_identifier, validate_edits,
};
use super::scope::{
    enclosing_def_or_class, fresh_name, indent_of, replace_ranges, scope_allows_rewrite,
};
use crate::names::{FileIndex, is_identifier_named, statement_around};
use crate::syntax::{Node, keyword_arg, parse, python_string_literal};
use crate::text_edit::Replacement;

/// Returns whether `leaf` names an array-producing `scikit-learn` preprocessing step.
fn is_array_producing_step(leaf: &str) -> bool {
    matches!(
        leaf,
        "SimpleImputer"
            | "KNNImputer"
            | "IterativeImputer"
            | "StandardScaler"
            | "MinMaxScaler"
            | "MaxAbsScaler"
            | "RobustScaler"
            | "Normalizer"
            | "PowerTransformer"
            | "QuantileTransformer"
            | "KBinsDiscretizer"
            | "PolynomialFeatures"
            | "ColumnTransformer"
            | "make_column_transformer"
    )
}

/// Chains `.set_output(transform="pandas")` onto preceding array steps in a pipeline.
pub(super) fn chain_preceding_pandas_output(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let parent = call.parent()?;
    let mut edits = Vec::new();
    if parent.kind() == "argument_list" {
        let pipe = parent.parent()?;
        if pipe.kind() != "call" || callee_leaf(&pipe).as_deref() != Some("make_pipeline") {
            return None;
        }
        for prev in call.prev_all() {
            if prev.kind() == "call"
                && callee_leaf(&prev).is_some_and(|leaf| is_array_producing_step(&leaf))
            {
                let end = prev.range().end;
                edits.push(Replacement {
                    range: end..end,
                    text: ".set_output(transform=\"pandas\")".to_owned(),
                });
            }
        }
    } else if parent.kind() == "tuple" {
        let list = parent.parent()?;
        let args = list.parent()?;
        let pipe = args.parent()?;
        if list.kind() != "list"
            || args.kind() != "argument_list"
            || pipe.kind() != "call"
            || callee_leaf(&pipe).as_deref() != Some("Pipeline")
        {
            return None;
        }
        for prev_tuple in parent.prev_all() {
            if prev_tuple.kind() != "tuple" {
                continue;
            }
            let tuple_items = non_comment_children(&prev_tuple);
            if let Some(step) = tuple_items.get(1)
                && step.kind() == "call"
                && callee_leaf(step).is_some_and(|leaf| is_array_producing_step(&leaf))
            {
                let end = step.range().end;
                edits.push(Replacement {
                    range: end..end,
                    text: ".set_output(transform=\"pandas\")".to_owned(),
                });
            }
        }
    }
    validate_edits(edits)
}

/// Parses `m["_merge"] == "left_only"|"right_only"` into `(m_name, expected_how, new_how)`.
fn parse_merge_indicator_filter(
    matched: &Node<'_>,
) -> Option<(String, &'static str, &'static str)> {
    if matched.kind() != "comparison_operator" {
        return None;
    }
    if !matched.children().any(|child| child.text() == "==") {
        return None;
    }
    let parts = non_comment_children(matched);
    let [left_expr, right_expr] = parts.as_slice() else {
        return None;
    };
    let side = python_string_literal(right_expr)?;
    let (expected_how, new_how) = match side.as_str() {
        "left_only" => ("left", "\"left_anti\""),
        "right_only" => ("right", "\"right_anti\""),
        _ => return None,
    };
    if left_expr.kind() != "subscript" {
        return None;
    }
    let m_inner = left_expr.field("value")?;
    if m_inner.kind() != "identifier"
        || python_string_literal(&left_expr.field("subscript")?).as_deref() != Some("_merge")
    {
        return None;
    }
    Some((m_inner.text().into_owned(), expected_how, new_how))
}

/// Rewrites a `pandas` `how="left", indicator=True` merge plus `_merge == "left_only"` filter to `left_anti`.
pub(super) fn pandas_merge_left_anti(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    let (m_name, expected_how, new_how) = parse_merge_indicator_filter(matched)?;
    let outer_sub = matched.parent()?;
    if outer_sub.kind() != "subscript"
        || !outer_sub
            .field("value")
            .is_some_and(|val| is_identifier_named(&val, &m_name))
        || outer_sub
            .field("subscript")
            .is_none_or(|sub| sub.range() != matched.range())
    {
        return None;
    }
    if outer_sub.parent().is_some_and(|p| {
        p.kind() == "attribute" && p.field("attribute").is_some_and(|a| a.text() == "drop")
    }) {
        return None;
    }
    let scope = enclosing_def_or_class(&outer_sub).unwrap_or_else(|| outer_sub.root().root());
    let use_count = scope
        .dfs()
        .filter(|node| is_identifier_named(node, &m_name) && !is_non_var_identifier(node))
        .count();
    if use_count != 3 {
        return None;
    }
    let stmt = statement_around(outer_sub.clone())?;
    let (_, assign) = find_binding_in_scope(&stmt, &m_name)?;
    let merge_call = assign.field("right")?;
    if merge_call.kind() != "call" || callee_leaf(&merge_call).as_deref() != Some("merge") {
        return None;
    }
    let how_val = keyword_arg(&merge_call, "how")?;
    if python_string_literal(&how_val).as_deref() != Some(expected_how) {
        return None;
    }
    let merge_args = merge_call.field("arguments")?;
    let items = non_comment_children(&merge_args);
    let ind_idx = items.iter().position(|item| {
        item.kind() == "keyword_argument"
            && item.field("name").is_some_and(|n| n.text() == "indicator")
            && item.field("value").is_some_and(|v| v.kind() == "true")
    })?;
    validate_edits(vec![
        replace_kwarg_value(&merge_call, "how", new_how)?,
        delete_delimited_span(&merge_args, &items, ind_idx, ind_idx, source)?,
        Replacement {
            range: outer_sub.range(),
            text: m_name,
        },
    ])
}

fn pick_lambda_param(expr: &Node<'_>) -> String {
    for candidate in ["d", "_d", "_df"] {
        if count_identifier_uses(expr, candidate) == 0 {
            return candidate.to_owned();
        }
    }
    "_frame".to_owned()
}

fn is_pandas_reduction(name: &str) -> bool {
    matches!(
        name,
        "sum"
            | "mean"
            | "median"
            | "min"
            | "max"
            | "std"
            | "var"
            | "count"
            | "nunique"
            | "size"
            | "first"
            | "last"
            | "prod"
            | "any"
            | "all"
    )
}

fn parse_groupby_agg_chain(node: &Node<'_>) -> Option<(String, String, String, String)> {
    if node.kind() != "call" {
        return None;
    }
    let (pos, kw) = call_args(node)?;
    if !pos.is_empty() || !kw.is_empty() {
        return None;
    }
    let func = node.field("function").filter(|f| f.kind() == "attribute")?;
    let agg = func.field("attribute")?.text().into_owned();
    if !is_pandas_reduction(&agg) {
        return None;
    }
    let sub = func.field("object").filter(|o| o.kind() == "subscript")?;
    let col = sub.field("subscript")?.text().into_owned();
    let gb_call = sub.field("value").filter(|v| v.kind() == "call")?;
    let (Some(df), gb_attr) = split_callee(&gb_call.field("function")?)? else {
        return None;
    };
    if gb_attr != "groupby" {
        return None;
    }
    let (gb_pos, gb_kw) = call_args(&gb_call)?;
    if !gb_kw.is_empty() || gb_pos.len() != 1 {
        return None;
    }
    let key = gb_pos[0].text().into_owned();
    Some((df, key, col, agg))
}

pub(super) fn pandas_aggregate_merge_back(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
) -> Option<Vec<Replacement>> {
    let call: &Node<'_> = matched;
    if call.kind() != "call" {
        return None;
    }
    let func = call.field("function").filter(|f| f.kind() == "attribute")?;
    let method = func.field("attribute")?.text();
    let receiver = func.field("object")?;
    let (pos, kw) = call_args(call)?;
    if method == "map" {
        if !kw.is_empty() || pos.len() != 1 || receiver.kind() != "subscript" {
            return None;
        }
        let map_df = receiver.field("value")?.text();
        let map_col = receiver.field("subscript")?.text();
        let (gb_df, key, col, agg) = parse_groupby_agg_chain(&pos[0])?;
        if gb_df != map_df || key != map_col {
            return None;
        }
        return Some(vec![Replacement {
            range: call.range(),
            text: format!("{gb_df}.groupby({key})[{col}].transform(\"{agg}\")"),
        }]);
    }
    if method == "merge" {
        let df_text = receiver.text();
        let right = pos.first()?;
        let on_node = find_kw(&kw, "on").or_else(|| pos.get(2))?;
        if let Some(how) = find_kw(&kw, "how").or_else(|| pos.get(1))
            && !matches!(python_string_literal(how)?.as_str(), "left" | "inner")
        {
            return None;
        }
        let reset = right
            .field("function")
            .filter(|f| f.kind() == "attribute")?;
        if right.kind() != "call" || reset.field("attribute")?.text() != "reset_index" {
            return None;
        }
        let rename_call = reset.field("object").filter(|o| o.kind() == "call")?;
        let rename_fn = rename_call
            .field("function")
            .filter(|f| f.kind() == "attribute")?;
        if rename_fn.field("attribute")?.text() != "rename" {
            return None;
        }
        let (r_pos, r_kw) = call_args(&rename_call)?;
        if !r_kw.is_empty() || r_pos.len() != 1 {
            return None;
        }
        let new_name = python_string_literal(&r_pos[0])?;
        if !is_valid_py_ident(&new_name) {
            return None;
        }
        let (gb_df, key, col, agg) = parse_groupby_agg_chain(&rename_fn.field("object")?)?;
        if gb_df != df_text || on_node.text() != key {
            return None;
        }
        return Some(vec![Replacement {
            range: call.range(),
            text: format!(
                "{df_text}.assign({new_name}={df_text}.groupby({key})[{col}].transform(\"{agg}\"))"
            ),
        }]);
    }
    None
}

pub(super) fn pandas_assign_echo_keywords(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let call: &Node<'_> = matched;
    if call.kind() != "call" {
        return None;
    }
    let stmt = statement_around(call.clone())?;
    let scope = enclosing_def_or_class(&stmt).unwrap_or_else(|| stmt.root().root());
    scope_allows_rewrite(&scope)?;
    let args = call.field("arguments")?;
    let mut echo_kwargs: Vec<(String, Node<'_>)> = Vec::new();
    for arg in args.named_children() {
        if arg.kind() == "keyword_argument"
            && let Some(k) = arg.field("name").filter(|n| n.kind() == "identifier")
            && let Some(v) = arg.field("value").filter(|n| n.kind() == "identifier")
            && k.text() == v.text()
        {
            echo_kwargs.push((k.text().into_owned(), v));
        }
    }
    if echo_kwargs.len() < 3 {
        return None;
    }
    let echo_names: BTreeSet<String> = echo_kwargs.iter().map(|(k, _)| k.clone()).collect();
    let mut bindings: BTreeMap<String, (Node<'_>, Node<'_>)> = BTreeMap::new();
    for prev in stmt.prev_all() {
        if prev.kind() == "comment" {
            continue;
        }
        if prev.kind() != "expression_statement" {
            break;
        }
        let Some(assign) = prev
            .named_children()
            .next()
            .filter(|n| n.kind() == "assignment")
        else {
            break;
        };
        let Some(lhs) = assign.field("left").filter(|n| n.kind() == "identifier") else {
            break;
        };
        let Some(rhs) = assign.field("right") else {
            break;
        };
        let name = lhs.text().into_owned();
        if !echo_names.contains(&name) || bindings.contains_key(&name) {
            break;
        }
        bindings.insert(name, (prev, rhs));
    }
    let mut edits = Vec::new();
    let mut inlined = 0usize;
    for (name, val_node) in &echo_kwargs {
        let Some((def_stmt, rhs)) = bindings.get(name) else {
            continue;
        };
        if count_identifier_uses(&scope, name) != 2 {
            continue;
        }
        edits.push(Replacement {
            range: full_stmt_removal_range(source, def_stmt)?,
            text: String::new(),
        });
        edits.push(Replacement {
            range: val_node.range(),
            text: rhs.text().into_owned(),
        });
        inlined += 1;
    }
    if echo_kwargs.len().saturating_sub(inlined) >= 3 || inlined == 0 {
        return None;
    }
    Some(edits)
}

pub(super) fn pandas_column_loop(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let loop_node: &Node<'_> = matched;
    if let Some(edits) = column_loop_fstring_assign(loop_node) {
        return Some(edits);
    }
    column_loop_reduction(loop_node, source)
}

fn column_loop_fstring_assign(loop_node: &Node<'_>) -> Option<Vec<Replacement>> {
    if loop_node.kind() != "for_statement" {
        return None;
    }
    let col_var = loop_node
        .field("left")
        .filter(|l| l.kind() == "identifier")?
        .text();
    let iter_text = loop_node.field("right")?.text().into_owned();
    let stmt = single_body_stmt(&loop_node.field("body")?)?;
    let assign = stmt
        .named_children()
        .next()
        .filter(|n| stmt.kind() == "expression_statement" && n.kind() == "assignment")?;
    let lhs = assign.field("left").filter(|n| n.kind() == "subscript")?;
    let dst_df = lhs.field("value")?.text();
    let dst_key = lhs.field("subscript")?;
    let rhs = assign.field("right").filter(|n| n.kind() == "call")?;
    let rhs_fn = rhs.field("function").filter(|f| f.kind() == "attribute")?;
    let method = rhs_fn.field("attribute")?.text();
    let rhs_args_node = rhs.field("arguments")?;
    let src_sub = rhs_fn.field("object").filter(|o| o.kind() == "subscript")?;
    let src_df = src_sub.field("value")?.text();
    let src_key = src_sub.field("subscript")?;
    if count_identifier_uses(&rhs_args_node, &col_var) > 0 {
        return None;
    }
    let rhs_args = rhs_args_node.text();
    let cols_expr = |key: &Node<'_>| {
        if key.kind() == "identifier" && key.text() == col_var {
            Some(iter_text.clone())
        } else if key.kind() == "string" && count_identifier_uses(key, &col_var) >= 1 {
            Some(format!("[{} for {col_var} in {iter_text}]", key.text()))
        } else {
            None
        }
    };
    let dst_cols = cols_expr(&dst_key)?;
    let src_cols = cols_expr(&src_key)?;
    let align_suffix = if dst_cols == src_cols {
        String::new()
    } else if src_cols == iter_text
        && let Some(suffix) = extract_fstring_suffix(&dst_key, &col_var)
    {
        format!(".add_suffix(\"{suffix}\")")
    } else {
        format!(".set_axis({dst_cols}, axis=1)")
    };
    Some(vec![Replacement {
        range: loop_node.range(),
        text: format!(
            "{dst_df}[{dst_cols}] = {src_df}[{src_cols}].{method}{rhs_args}{align_suffix}"
        ),
    }])
}

fn extract_fstring_suffix(node: &Node<'_>, var: &str) -> Option<String> {
    if node.kind() != "string" {
        return None;
    }
    let text = node.text();
    let body = text
        .strip_prefix("f\"")
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| text.strip_prefix("f'").and_then(|s| s.strip_suffix('\'')))?;
    let rest = body.strip_prefix(&format!("{{{var}}}"))?;
    if rest.contains('{') || rest.contains('}') || rest.contains('"') {
        return None;
    }
    Some(rest.to_owned())
}

fn column_loop_reduction(loop_node: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    let clause = if loop_node.kind() == "for_statement" {
        loop_node.clone()
    } else {
        loop_node
            .named_children()
            .find(|n| n.kind() == "for_in_clause")?
    };
    // A tuple is one column key when used as a frame subscript.
    if matches!(
        clause.field("right")?.kind().as_ref(),
        "tuple" | "string" | "set"
    ) {
        return None;
    }
    let (col_var, iter_text) = match loop_node.kind().as_ref() {
        "for_statement" => (
            loop_node
                .field("left")
                .filter(|l| l.kind() == "identifier")?
                .text()
                .into_owned(),
            loop_node.field("right")?.text().into_owned(),
        ),
        "list_comprehension" | "dictionary_comprehension" => {
            let mut clauses = loop_node
                .named_children()
                .filter(|n| matches!(n.kind().as_ref(), "for_in_clause" | "if_clause"));
            let clause = clauses.next()?;
            if clause.kind() != "for_in_clause" || clauses.next().is_some() {
                return None;
            }
            (
                clause
                    .field("left")
                    .filter(|l| l.kind() == "identifier")?
                    .text()
                    .into_owned(),
                clause.field("right")?.text().into_owned(),
            )
        }
        _ => return None,
    };
    if loop_node.kind() == "list_comprehension" {
        let vec_expr =
            vectorize_column_expr(&loop_node.field("body")?, &col_var, &iter_text, source)?;
        return Some(vec![Replacement {
            range: loop_node.range(),
            text: format!("{vec_expr}.tolist()"),
        }]);
    }
    if loop_node.kind() == "dictionary_comprehension" {
        let body = loop_node.field("body").filter(|b| b.kind() == "pair")?;
        if body.field("key")?.text() != col_var {
            return None;
        }
        let vec_expr = vectorize_column_expr(&body.field("value")?, &col_var, &iter_text, source)?;
        return Some(vec![Replacement {
            range: loop_node.range(),
            text: format!("{vec_expr}.to_dict()"),
        }]);
    }
    column_loop_reduction_for(loop_node, &col_var, &iter_text, source)
}

fn column_loop_reduction_for(
    loop_node: &Node<'_>,
    col_var: &str,
    iter_text: &str,
    source: &str,
) -> Option<Vec<Replacement>> {
    let stmt = single_body_stmt(&loop_node.field("body")?)?;
    if stmt.kind() != "expression_statement" {
        return None;
    }
    let expr = stmt.named_children().next()?;
    if expr.kind() == "call"
        && let Some((Some(out), attr)) = expr.field("function").and_then(|f| split_callee(&f))
        && attr == "append"
    {
        let (pos, kw) = call_args(&expr)?;
        if !kw.is_empty() || pos.len() != 1 {
            return None;
        }
        let arg = &pos[0];
        if arg.kind() == "tuple" {
            let items: Vec<Node<'_>> = arg.named_children().collect();
            if items.len() == 2 && items[0].text() == col_var {
                let vec_expr = vectorize_column_expr(&items[1], col_var, iter_text, source)?;
                return Some(vec![Replacement {
                    range: loop_node.range(),
                    text: format!("{out}.extend({vec_expr}.items())"),
                }]);
            }
        }
        let vec_expr = vectorize_column_expr(arg, col_var, iter_text, source)?;
        return Some(vec![Replacement {
            range: loop_node.range(),
            text: format!("{out}.extend({vec_expr}.tolist())"),
        }]);
    }
    if expr.kind() == "assignment" {
        let lhs = expr.field("left").filter(|l| l.kind() == "subscript")?;
        if lhs.field("subscript")?.text() != col_var {
            return None;
        }
        let out = lhs.field("value")?.text();
        let vec_expr = vectorize_column_expr(&expr.field("right")?, col_var, iter_text, source)?;
        return Some(vec![Replacement {
            range: loop_node.range(),
            text: format!("{out}.update({vec_expr}.to_dict())"),
        }]);
    }
    None
}

fn vectorize_column_expr(
    node: &Node<'_>,
    col_var: &str,
    iter_text: &str,
    source: &str,
) -> Option<String> {
    match node.kind().as_ref() {
        "parenthesized_expression" => {
            let inner = node.named_children().next()?;
            vectorize_column_expr(&inner, col_var, iter_text, source)
        }
        "subscript" => {
            let sub = node.field("subscript")?;
            if sub.kind() == "identifier" && sub.text() == col_var {
                let frame = node.field("value")?.text();
                return Some(format!("{frame}[{iter_text}]"));
            }
            None
        }
        "call" => {
            let func = node.field("function").filter(|f| f.kind() == "attribute")?;
            let method = func.field("attribute")?.text();
            let obj = func.field("object")?;
            let args = node.field("arguments")?;
            if count_identifier_uses(&args, col_var) > 0 {
                return None;
            }
            let inner = vectorize_column_expr(&obj, col_var, iter_text, source)?;
            Some(format!("{inner}.{method}{}", args.text()))
        }
        "binary_operator" => {
            let left = node.field("left")?;
            let right = node.field("right")?;
            let op = source[left.range().end..right.range().start].trim();
            let method = match op {
                "+" => "add",
                "-" => "sub",
                "*" => "mul",
                "/" => "div",
                _ => return None,
            };
            if count_identifier_uses(&right, col_var) > 0 {
                return None;
            }
            let lhs_vec = vectorize_column_expr(&left, col_var, iter_text, source)?;
            Some(format!("{lhs_vec}.{method}({}, axis=0)", right.text()))
        }
        _ => None,
    }
}

pub(super) fn pandas_column_loop_to_long(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let node: &Node<'_> = matched;
    if node.kind() == "list_comprehension" {
        return column_loop_to_long_comp(node, source);
    }
    if node.kind() == "for_statement" {
        return column_loop_to_long_for(node, source);
    }
    None
}

fn extract_melt_spec(expr: &Node<'_>, col_var: &str, value_vars: &str) -> Option<String> {
    let mut var_name: Option<String> = None;
    let mut value_name: Option<String> = None;
    let mut df_text: Option<String> = None;
    let mut id_vars: Vec<String> = Vec::new();
    for node in expr.dfs() {
        if node.kind() == "call"
            && let Some(func) = node.field("function").filter(|f| f.kind() == "attribute")
        {
            let attr = func.field("attribute")?.text();
            let (_, kw) = call_args(&node)?;
            if attr == "assign" {
                for (k, v) in &kw {
                    if v.text() == col_var {
                        var_name = Some(k.clone());
                    }
                }
            } else if attr == "rename"
                && let Some(cols_dict) =
                    find_kw(&kw, "columns").filter(|d| d.kind() == "dictionary")
            {
                for pair in cols_dict.named_children().filter(|p| p.kind() == "pair") {
                    if pair.field("key").is_some_and(|k| k.text() == col_var)
                        && let Some(v) = pair.field("value").and_then(|v| python_string_literal(&v))
                    {
                        value_name = Some(v);
                    }
                }
            }
        }
        if node.kind() == "subscript"
            && let Some(sub) = node.field("subscript").filter(|s| s.kind() == "list")
        {
            let items: Vec<Node<'_>> = sub.named_children().collect();
            if items.iter().any(|it| it.text() == col_var) {
                df_text = Some(node.field("value")?.text().into_owned());
                id_vars = items
                    .iter()
                    .filter(|it| it.text() != col_var)
                    .map(|it| it.text().into_owned())
                    .collect();
            }
        }
    }
    let df = df_text?;
    let value_col = value_name?;
    let var_arg = match var_name {
        Some(v) => format!(", var_name=\"{v}\""),
        None => String::new(),
    };
    Some(format!(
        "{df}.melt(id_vars=[{}], value_vars={value_vars}{var_arg}, value_name=\"{value_col}\")",
        id_vars.join(", ")
    ))
}

fn is_pd_concat_of(
    node: &Node<'_>,
    target_text: Option<&str>,
    target_range: Option<Range<usize>>,
) -> bool {
    if node.kind() != "call" {
        return false;
    }
    let Some(func) = node.field("function") else {
        return false;
    };
    if !matches!(func.text().as_ref(), "pd.concat" | "pandas.concat") {
        return false;
    }
    let Some((pos, _)) = call_args(node) else {
        return false;
    };
    let Some(first) = pos.first() else {
        return false;
    };
    if let Some(range) = target_range {
        return first.range() == range;
    }
    target_text.is_some_and(|t| first.text() == t)
}

fn column_loop_to_long_comp(comp: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    let mut clauses = comp
        .named_children()
        .filter(|n| matches!(n.kind().as_ref(), "for_in_clause" | "if_clause"));
    let clause = clauses.next()?;
    if clause.kind() != "for_in_clause" || clauses.next().is_some() {
        return None;
    }
    let col_var = clause
        .field("left")
        .filter(|l| l.kind() == "identifier")?
        .text();
    let value_vars = clause.field("right")?.text();
    let melt = extract_melt_spec(&comp.field("body")?, &col_var, &value_vars)?;
    if let Some(args) = comp.parent().filter(|p| p.kind() == "argument_list")
        && let Some(concat_call) = args
            .parent()
            .filter(|p| is_pd_concat_of(p, None, Some(comp.range())))
    {
        return Some(vec![Replacement {
            range: concat_call.range(),
            text: melt,
        }]);
    }
    let assign = comp.parent().filter(|p| p.kind() == "assignment")?;
    let parts_var = assign
        .field("left")
        .filter(|l| l.kind() == "identifier")?
        .text();
    let def_stmt = assign
        .parent()
        .filter(|p| p.kind() == "expression_statement")?;
    let scope = enclosing_def_or_class(&def_stmt).unwrap_or_else(|| def_stmt.root().root());
    if count_identifier_uses(&scope, &parts_var) != 2 {
        return None;
    }
    let next_stmt = def_stmt.next()?;
    let concat_call = next_stmt
        .dfs()
        .find(|n| is_pd_concat_of(n, Some(&parts_var), None))?;
    Some(vec![
        Replacement {
            range: full_stmt_removal_range(source, &def_stmt)?,
            text: String::new(),
        },
        Replacement {
            range: concat_call.range(),
            text: melt,
        },
    ])
}

fn column_loop_to_long_for(loop_node: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    let col_var = loop_node
        .field("left")
        .filter(|l| l.kind() == "identifier")?
        .text();
    let value_vars = loop_node.field("right")?.text();
    let prev_stmt = loop_node.prev()?;
    let init = prev_stmt
        .named_children()
        .next()
        .filter(|n| prev_stmt.kind() == "expression_statement" && n.kind() == "assignment")?;
    let parts_var = init
        .field("left")
        .filter(|l| l.kind() == "identifier")?
        .text();
    if init.field("right")?.text() != "[]" {
        return None;
    }
    let next_stmt = loop_node.next()?;
    let scope = enclosing_def_or_class(loop_node).unwrap_or_else(|| loop_node.root().root());
    if count_identifier_uses(&scope, &parts_var) != 3 {
        return None;
    }
    let concat_call = next_stmt
        .dfs()
        .find(|n| is_pd_concat_of(n, Some(&parts_var), None))?;
    let body = loop_node.field("body")?;
    let statements = non_comment_children(&body);
    if statements.len() > 2
        || statements
            .iter()
            .any(|stmt| stmt.kind() != "expression_statement")
        || statements.len() == 2
            && statements[0].named_children().next()?.field("left")?.kind() != "identifier"
    {
        return None;
    }
    let melt = extract_melt_spec(&loop_node.field("body")?, &col_var, &value_vars)?;
    Some(vec![
        Replacement {
            range: full_stmt_removal_range(source, &prev_stmt)?,
            text: String::new(),
        },
        Replacement {
            range: full_stmt_removal_range(source, loop_node)?,
            text: String::new(),
        },
        Replacement {
            range: concat_call.range(),
            text: melt,
        },
    ])
}

fn loop_escapes_before_post_concat(loop_node: &Node<'_>) -> bool {
    loop_node.dfs().any(|n| {
        matches!(
            n.kind().as_ref(),
            "return_statement" | "yield" | "raise_statement" | "function_definition" | "await"
        ) || (n.kind() == "else_clause"
            && n.parent().is_some_and(|p| p.range() == loop_node.range()))
    })
}

pub(super) fn pandas_concat_in_loop(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let assign: &Node<'_> = matched;
    if assign.kind() != "assignment" {
        return None;
    }
    let out_text = assign.field("left")?.text().into_owned();
    let rhs = assign.field("right")?;
    let (concat_call, chain_suffix) = if rhs.kind() == "call"
        && rhs
            .field("function")
            .is_some_and(|f| matches!(f.text().as_ref(), "pd.concat" | "pandas.concat" | "concat"))
    {
        (rhs.clone(), String::new())
    } else if rhs.kind() == "call"
        && let Some(fn_attr) = rhs.field("function").filter(|f| f.kind() == "attribute")
        && let Some(inner) = fn_attr.field("object").filter(|o| o.kind() == "call")
        && inner
            .field("function")
            .is_some_and(|f| matches!(f.text().as_ref(), "pd.concat" | "pandas.concat" | "concat"))
    {
        let suffix = source[inner.range().end..rhs.range().end].to_owned();
        (inner, suffix)
    } else {
        return None;
    };
    let concat_fn = concat_call.field("function")?.text();
    let (pos, kw) = call_args(&concat_call)?;
    let seq = pos
        .first()
        .filter(|n| matches!(n.kind().as_ref(), "list" | "tuple"))?;
    let items: Vec<Node<'_>> = seq.named_children().collect();
    if items.len() != 2 || items[0].text() != out_text || items[1].kind() == "list_splat" {
        return None;
    }
    let piece = items[1].text();
    let stmt = assign
        .parent()
        .filter(|p| p.kind() == "expression_statement")?;
    let loop_node = stmt
        .ancestors()
        .find(|a| matches!(a.kind().as_ref(), "for_statement" | "while_statement"))?;
    if loop_escapes_before_post_concat(&loop_node)
        || count_identifier_uses(&loop_node, &out_text) != 2
    {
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
            text: format!("\n{indent}{out_text} = {concat_fn}({frames}{extra}){chain_suffix}"),
        },
    ])
}

pub(super) fn pandas_csv_round_trip(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
) -> Option<Vec<Replacement>> {
    let write_call: &Node<'_> = matched;
    if write_call.kind() != "call" {
        return None;
    }
    let write_fn = write_call
        .field("function")
        .filter(|f| f.kind() == "attribute")?;
    let write_attr = write_fn.field("attribute")?;
    if write_attr.text() != "to_csv" {
        return None;
    }
    let (w_pos, w_kw) = call_args(write_call)?;
    let path_node = w_pos.first()?;
    if w_pos.len() != 1 || w_kw.iter().any(|(k, _)| k != "index") {
        return None;
    }
    let path_text = path_node.text().into_owned();
    let scope = if path_node.kind() == "string" {
        // The same file can have readers in several functions.
        write_call.root().root()
    } else {
        let stmt = statement_around(write_call.clone())?;
        let (_, binding) = find_binding_in_scope(&stmt, &path_text)?;
        if !binding
            .field("right")?
            .dfs()
            .any(|n| replace_literal_ext(&n, &[".csv"], ".parquet").is_some())
        {
            return None;
        }
        enclosing_def_or_class(write_call).unwrap_or_else(|| write_call.root().root())
    };
    scope_allows_rewrite(&scope)?;
    let mut edits = vec![Replacement {
        range: write_attr.range(),
        text: "to_parquet".to_owned(),
    }];
    let collect_reads = |search_root: &Node<'_>, edits: &mut Vec<Replacement>| -> Option<bool> {
        let mut found = false;
        for node in search_root.dfs() {
            if node.kind() == "call"
                && let Some(func) = node.field("function").filter(|f| f.kind() == "attribute")
                && let Some(attr) = func.field("attribute").filter(|a| a.text() == "read_csv")
                && let Some((r_pos, r_kw)) = call_args(&node)
                && r_pos.len() == 1
                && r_pos[0].text() == path_text
            {
                if !r_kw.is_empty() {
                    return None;
                }
                found = true;
                edits.push(Replacement {
                    range: attr.range(),
                    text: "read_parquet".to_owned(),
                });
            }
        }
        Some(found)
    };
    if !collect_reads(&scope, &mut edits)? {
        return None;
    }
    rename_scope_path_ext(&scope, path_node, &[".csv"], ".parquet", &mut edits);
    dedup_replacements(edits)
}

fn rename_scope_path_ext(
    scope: &Node<'_>,
    path_node: &Node<'_>,
    exts: &[&str],
    new_ext: &str,
    edits: &mut Vec<Replacement>,
) {
    if let Some(renamed) = replace_literal_ext(path_node, exts, new_ext) {
        let orig = path_node.text();
        for lit in scope.dfs() {
            if lit.kind() == "string" && lit.text() == orig {
                edits.push(Replacement {
                    range: lit.range(),
                    text: renamed.clone(),
                });
            }
        }
        return;
    }
    if path_node.kind() == "identifier" {
        let var = path_node.text();
        for node in scope.dfs() {
            if node.kind() == "assignment"
                && node.field("left").is_some_and(|l| l.text() == var)
                && let Some(rhs) = node.field("right")
            {
                for lit in rhs.dfs() {
                    if let Some(renamed) = replace_literal_ext(&lit, exts, new_ext) {
                        edits.push(Replacement {
                            range: lit.range(),
                            text: renamed,
                        });
                    }
                }
            }
        }
        return;
    }
    for lit in path_node.dfs() {
        if let Some(renamed) = replace_literal_ext(&lit, exts, new_ext) {
            let orig = lit.text();
            for other in scope.dfs() {
                if other.kind() == "string" && other.text() == orig {
                    edits.push(Replacement {
                        range: other.range(),
                        text: renamed.clone(),
                    });
                }
            }
        }
    }
}

pub(super) fn pandas_filter_before_frame(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let comp: &Node<'_> = matched;
    if comp.kind() != "list_comprehension" {
        return None;
    }
    let args_node = comp.parent().filter(|p| p.kind() == "argument_list")?;
    let df_call = args_node.parent().filter(|p| p.kind() == "call")?;
    let (pos, kw) = call_args(&df_call)?;
    if pos.len() != 1 || pos[0].range() != comp.range() {
        return None;
    }
    let mut clauses = comp
        .named_children()
        .filter(|n| matches!(n.kind().as_ref(), "for_in_clause" | "if_clause"));
    let for_clause = clauses.next().filter(|c| c.kind() == "for_in_clause")?;
    let if_clause = clauses.next().filter(|c| c.kind() == "if_clause")?;
    if clauses.next().is_some() {
        return None;
    }
    let row_var = for_clause
        .field("left")
        .filter(|l| l.kind() == "identifier")?
        .text();
    let iter_text = for_clause.field("right")?.text();
    let body = comp.field("body")?;
    let slice_suffix = if body.kind() == "identifier" && body.text() == row_var {
        String::new()
    } else if body.kind() == "subscript"
        && body.field("value").is_some_and(|v| v.text() == row_var)
        && let Some(sub) = body.field("subscript").filter(|s| s.kind() == "slice")
    {
        format!(".iloc[:, {}]", sub.text())
    } else {
        return None;
    };
    let cond = if_clause.named_children().next()?;
    if (find_kw(&kw, "columns").is_some()
        && cond.dfs().any(|n| {
            n.kind() == "subscript" && n.field("subscript").is_some_and(|s| s.kind() == "integer")
        }))
        || cond.dfs().any(|n| {
            n.kind() == "comparison_operator"
                && n.children()
                    .any(|c| matches!(c.kind().as_ref(), "in" | "not in"))
                && n.named_children()
                    .last()
                    .is_some_and(|right| count_identifier_uses(&right, &row_var) > 0)
        })
    {
        return None;
    }
    let cond_d = translate_row_filter_cond(&cond, &row_var, "d", source)?;
    let fn_text = df_call.field("function")?.text();
    let kw_suffix = format_pos_and_kwargs(&[], &kw);
    Some(vec![Replacement {
        range: df_call.range(),
        text: format!(
            "{fn_text}({iter_text}{kw_suffix}).loc[lambda d: {cond_d}]{slice_suffix}.reset_index(drop=True)"
        ),
    }])
}

fn translate_boolean_expr(
    node: &Node<'_>,
    source: &str,
    recurse: &dyn Fn(&Node<'_>) -> Option<String>,
    operand: &dyn Fn(&Node<'_>) -> Option<String>,
) -> Option<String> {
    match node.kind().as_ref() {
        "parenthesized_expression" => {
            let inner = node.named_children().next()?;
            Some(format!("({})", recurse(&inner)?))
        }
        "boolean_operator" => {
            let left = node.field("left")?;
            let right = node.field("right")?;
            let op = source[left.range().end..right.range().start].trim();
            let bit_op = match op {
                "and" => "&",
                "or" => "|",
                _ => return None,
            };
            let l = recurse(&left)?;
            let r = recurse(&right)?;
            Some(format!("({l}) {bit_op} ({r})"))
        }
        "not_operator" => {
            let arg = node.field("argument")?;
            Some(format!("~({})", recurse(&arg)?))
        }
        "comparison_operator" => {
            let parts: Vec<Node<'_>> = node.named_children().collect();
            if parts.len() != 2 {
                return None;
            }
            let op = source[parts[0].range().end..parts[1].range().start].trim();
            let l = operand(&parts[0])?;
            let r = operand(&parts[1])?;
            match op {
                "==" | "!=" | "<" | "<=" | ">" | ">=" => Some(format!("{l} {op} {r}")),
                "in" => Some(format!("{l}.isin({r})")),
                "not in" => Some(format!("~{l}.isin({r})")),
                _ => None,
            }
        }
        _ => None,
    }
}

fn translate_row_filter_cond(
    node: &Node<'_>,
    row_var: &str,
    df_var: &str,
    source: &str,
) -> Option<String> {
    translate_boolean_expr(
        node,
        source,
        &|n| translate_row_filter_cond(n, row_var, df_var, source),
        &|n| translate_row_filter_atom(n, row_var, df_var),
    )
}

fn translate_row_filter_atom(node: &Node<'_>, row_var: &str, df_var: &str) -> Option<String> {
    if node.kind() == "subscript" && node.field("value").is_some_and(|v| v.text() == row_var) {
        let sub = node.field("subscript")?;
        if sub.kind() == "integer" || python_string_literal(&sub).is_some() {
            return Some(format!("{df_var}[{}]", sub.text()));
        }
        return None;
    }
    if count_identifier_uses(node, row_var) > 0 {
        return None;
    }
    Some(node.text().into_owned())
}

fn extract_filter_step<'t>(stmt: &Node<'t>, df_name: &str) -> Option<Node<'t>> {
    if stmt.kind() != "expression_statement" {
        return None;
    }
    let assign = stmt
        .named_children()
        .next()
        .filter(|n| n.kind() == "assignment")?;
    if assign.field("left")?.text() != df_name {
        return None;
    }
    let rhs = assign.field("right").filter(|n| n.kind() == "subscript")?;
    let val = rhs.field("value")?;
    let is_df_direct = val.kind() == "identifier" && val.text() == df_name;
    let is_df_loc = val.kind() == "attribute"
        && val.field("object").is_some_and(|o| o.text() == df_name)
        && val.field("attribute").is_some_and(|a| a.text() == "loc");
    if !is_df_direct && !is_df_loc {
        return None;
    }
    let subs: Vec<Node<'t>> = rhs.field_children("subscript").collect();
    if subs.len() != 1 {
        return None;
    }
    Some(subs[0].clone())
}

fn rewrite_df_ladder(
    first: &Node<'_>,
    source: &str,
    render_step: impl Fn(&Node<'_>, &str) -> Option<String>,
) -> Option<Vec<Replacement>> {
    if first.kind() != "expression_statement" {
        return None;
    }
    let assign = first
        .named_children()
        .next()
        .filter(|n| n.kind() == "assignment")?;
    let df_name = assign
        .field("left")
        .filter(|l| l.kind() == "identifier")?
        .text()
        .into_owned();
    let indent = indent_of(source, first)?;
    let mut steps = vec![render_step(first, &df_name)?];
    let mut last_end = first.range().end;
    for next in first.next_all() {
        if next.kind() == "comment" {
            let gap = &source[last_end..next.range().start];
            if gap.contains('\n') {
                return None;
            }
            steps
                .last_mut()?
                .push_str(&source[last_end..next.range().end]);
            last_end = next.range().end;
            continue;
        }
        let Some(step) = render_step(&next, &df_name) else {
            break;
        };
        steps.push(step);
        last_end = next.range().end;
    }
    if steps.len() < 3 {
        return None;
    }
    let mut lines = vec![format!("{df_name} = ("), format!("{indent}    {df_name}")];
    for step in steps {
        lines.push(format!("{indent}    {step}"));
    }
    lines.push(format!("{indent})"));
    Some(vec![Replacement {
        range: first.range().start..last_end,
        text: lines.join("\n"),
    }])
}

pub(super) fn pandas_filter_ladder(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
) -> Option<Vec<Replacement>> {
    rewrite_df_ladder(matched, source, |stmt, df_name| {
        let cond = extract_filter_step(stmt, df_name)?;
        if cond.kind() == "lambda" {
            Some(format!(".loc[{}]", cond.text()))
        } else {
            let param = pick_lambda_param(&cond);
            let rewritten = substitute_identifier(&cond, source, df_name, &param);
            Some(format!(".loc[lambda {param}: {rewritten}]"))
        }
    })
}

fn extract_col_write_step<'t>(stmt: &Node<'t>, df_name: &str) -> Option<(String, Node<'t>)> {
    if stmt.kind() != "expression_statement" {
        return None;
    }
    let assign = stmt
        .named_children()
        .next()
        .filter(|n| n.kind() == "assignment")?;
    let lhs = assign.field("left").filter(|l| l.kind() == "subscript")?;
    if lhs.field("value")?.text() != df_name {
        return None;
    }
    let key = python_string_literal(&lhs.field("subscript")?)?;
    if !is_valid_py_ident(&key) {
        return None;
    }
    Some((key, assign.field("right")?))
}

pub(super) fn pandas_frame_column_write(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let first: &Node<'_> = matched;
    if first.kind() != "expression_statement" {
        return None;
    }
    let assign = first
        .named_children()
        .next()
        .filter(|n| n.kind() == "assignment")?;
    let lhs = assign.field("left").filter(|l| l.kind() == "subscript")?;
    let df_name = lhs
        .field("value")
        .filter(|v| v.kind() == "identifier")?
        .text()
        .into_owned();
    let indent = indent_of(source, first)?;
    let mut steps = vec![extract_col_write_step(first, &df_name)?];
    let mut comments = BTreeMap::new();
    let mut last_node = first.clone();
    for next in first.next_all() {
        if next.kind() == "comment" {
            if source[last_node.range().end..next.range().start].contains('\n') {
                return None;
            }
            comments.insert(steps.len() - 1, next.text().into_owned());
            last_node = next;
            continue;
        }
        let Some(step) = extract_col_write_step(&next, &df_name) else {
            break;
        };
        steps.push(step);
        last_node = next;
    }
    let mut seen = BTreeSet::new();
    let mut entries = Vec::new();
    for (col, rhs) in &steps {
        if !seen.insert(col.clone()) {
            return None;
        }
        // A dynamic selection or attribute can read an earlier column too.
        if seen.len() > 1
            && rhs.dfs().any(|n| {
                (n.kind() == "subscript"
                    && n.field("value").is_some_and(|v| v.text() == df_name)
                    && n.field("subscript")
                        .and_then(|s| python_string_literal(&s))
                        .is_none())
                    || (n.kind() == "attribute"
                        && n.field("object").is_some_and(|v| v.text() == df_name)
                        && n.field("attribute")
                            .is_some_and(|attr| seen.contains(attr.text().as_ref())))
            })
        {
            return None;
        }
        let reads_earlier = rhs.dfs().any(|n| {
            n.kind() == "subscript"
                && n.field("value").is_some_and(|v| v.text() == df_name)
                && n.field("subscript")
                    .and_then(|s| python_string_literal(&s))
                    .is_some_and(|k| seen.contains(&k) && k != *col)
        });
        let val_expr = if reads_earlier {
            let pandas = super::python_edit::module_import_alias(index, "pandas")?;
            let mut columns = Vec::new();
            for usage in rhs.dfs().filter(|n| is_identifier_use(n, &df_name)) {
                let sub = usage.parent().filter(|n| n.kind() == "subscript")?;
                let key = sub.field("subscript")?;
                python_string_literal(&key)?;
                columns.push((sub.range(), format!("{pandas}.col({})", key.text())));
            }
            replace_ranges(source, rhs.range(), &columns)
        } else {
            rhs.text().into_owned()
        };
        entries.push(format!("{col}={val_expr}"));
    }
    let mut end_offset = last_node.range().end;
    let is_return = last_node.next().is_some_and(|next| {
        if next.kind() == "return_statement"
            && next
                .named_children()
                .next()
                .is_some_and(|v| v.text() == df_name)
        {
            end_offset = next.range().end;
            true
        } else {
            false
        }
    });
    let prefix = if is_return {
        format!("return {df_name}.assign(")
    } else {
        format!("{df_name} = {df_name}.assign(")
    };
    let text = if entries.len() == 1 && comments.is_empty() {
        format!("{prefix}{})", entries[0])
    } else {
        let body = entries
            .iter()
            .enumerate()
            .map(|(i, e)| match comments.get(&i) {
                Some(comment) => format!("{indent}    {e},  {comment}"),
                None => format!("{indent}    {e},"),
            })
            .collect::<Vec<_>>()
            .join("\n");
        format!("{prefix}\n{body}\n{indent})")
    };
    Some(vec![Replacement {
        range: first.range().start..end_offset,
        text,
    }])
}

pub(super) fn pandas_frame_growth_in_loop(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let assign: &Node<'_> = matched;
    if assign.kind() != "assignment" {
        return None;
    }
    let lhs = assign.field("left").filter(|l| l.kind() == "subscript")?;
    let loc_attr = lhs.field("value").filter(|v| v.kind() == "attribute")?;
    if loc_attr.field("attribute")?.text() != "loc" {
        return None;
    }
    let df_name = loc_attr.field("object")?.text().into_owned();
    let row_expr = assign
        .field("right")
        .filter(|row| row.kind() != "expression_list")?
        .text();
    let stmt = assign
        .parent()
        .filter(|p| p.kind() == "expression_statement")?;
    let loop_node = stmt
        .ancestors()
        .find(|a| matches!(a.kind().as_ref(), "for_statement" | "while_statement"))?;
    if loop_has_control_escape(&loop_node) || count_identifier_uses(&loop_node, &df_name) != 2 {
        return None;
    }
    let indent = indent_of(source, &loop_node)?;
    let after_loop = line_end_after(&loop_node, source)?;
    let rows_var = fresh_name(index, "rows");
    let pd_alias = module_alias(index, "pandas", "pd");
    if let Some(prev) = loop_node.prev()
        && prev.kind() == "expression_statement"
        && let Some(init) = prev
            .named_children()
            .next()
            .filter(|n| n.kind() == "assignment")
        && init.field("left").is_some_and(|l| l.text() == df_name)
        && let Some(rhs) = init.field("right").filter(|r| r.kind() == "call")
        && rhs
            .field("function")
            .is_some_and(|f| matches!(f.text().as_ref(), "pd.DataFrame" | "pandas.DataFrame"))
        && let Some((pos, kw)) = call_args(&rhs)
        && pos.is_empty()
    {
        let df_fn = rhs.field("function")?.text();
        let kw_suffix = format_pos_and_kwargs(&[], &kw);
        return Some(vec![
            Replacement {
                range: prev.range(),
                text: format!("{rows_var} = []"),
            },
            Replacement {
                range: assign.range(),
                text: format!("{rows_var}.append({row_expr})"),
            },
            Replacement {
                range: after_loop..after_loop,
                text: format!("\n{indent}{df_name} = {df_fn}({rows_var}{kw_suffix})"),
            },
        ]);
    }
    Some(vec![
        Replacement {
            range: loop_node.range().start..loop_node.range().start,
            text: format!("{rows_var} = []\n{indent}"),
        },
        Replacement {
            range: assign.range(),
            text: format!("{rows_var}.append({row_expr})"),
        },
        Replacement {
            range: after_loop..after_loop,
            text: format!(
                "\n{indent}{df_name} = {pd_alias}.concat([{df_name}, {pd_alias}.DataFrame({rows_var}, columns={df_name}.columns)], ignore_index=True)"
            ),
        },
    ])
}

pub(super) fn pandas_frame_rebuilt_from_columns(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
) -> Option<Vec<Replacement>> {
    let call: &Node<'_> = matched;
    if call.kind() != "call" {
        return None;
    }
    let (pos, kw) = call_args(call)?;
    if !kw.is_empty() || pos.len() != 1 || pos[0].kind() != "dictionary" {
        return None;
    }
    let mut raw_name: Option<String> = None;
    let mut src_cols = Vec::new();
    let mut renames = Vec::new();
    let mut seen_src = BTreeSet::new();
    for pair in pos[0].named_children() {
        if pair.kind() != "pair" {
            return None;
        }
        let key_node = pair.field("key")?;
        let new_col = python_string_literal(&key_node)?;
        let val = pair.field("value").filter(|v| v.kind() == "subscript")?;
        let raw = val.field("value")?.text().into_owned();
        if let Some(prev) = &raw_name {
            if *prev != raw {
                return None;
            }
        } else {
            raw_name = Some(raw);
        }
        let sub_node = val.field("subscript")?;
        let old_col = python_string_literal(&sub_node)?;
        if !seen_src.insert(old_col.clone()) {
            return None;
        }
        src_cols.push(sub_node.text().into_owned());
        if old_col != new_col {
            renames.push(format!("{}: {}", sub_node.text(), key_node.text()));
        }
    }
    let raw = raw_name?;
    let stmt = statement_around(call.clone())?;
    let frame = if let Some((_, binding)) = find_binding_in_scope(&stmt, &raw) {
        let rhs = binding.field("right")?;
        rhs.kind() == "call"
            && matches!(
                rhs.field("function")?.text().as_ref(),
                "pd.DataFrame" | "pandas.DataFrame" | "pd.read_csv" | "pd.read_parquet"
            )
    } else {
        let function = call
            .ancestors()
            .find(|n| n.kind() == "function_definition")?;
        function.field("parameters")?.named_children().any(|param| {
            param.kind() == "typed_parameter"
                && param
                    .named_children()
                    .next()
                    .is_some_and(|n| n.text() == raw)
                && param.field("type").is_some_and(|ty| {
                    matches!(
                        ty.text().as_ref(),
                        "pd.DataFrame" | "pandas.DataFrame" | "DataFrame"
                    )
                })
        })
    };
    if !frame {
        return None;
    }
    if src_cols.len() < 3 {
        return None;
    }
    let text = if renames.is_empty() {
        format!("{raw}[[{}]]", src_cols.join(", "))
    } else {
        format!(
            "{raw}[[{}]].rename(columns={{{}}})",
            src_cols.join(", "),
            renames.join(", ")
        )
    };
    Some(vec![Replacement {
        range: call.range(),
        text,
    }])
}

pub(super) fn pandas_groupby_loop_collects(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let loop_node: &Node<'_> = matched;
    if loop_node.kind() != "for_statement" {
        return None;
    }
    let (key_var, part_var, df_text, gb_key_text, gb_key_lit) =
        extract_groupby_loop_header(loop_node)?;
    let prev_stmt = loop_node.prev()?;
    let init = prev_stmt
        .named_children()
        .next()
        .filter(|n| prev_stmt.kind() == "expression_statement" && n.kind() == "assignment")?;
    let rows_var = init
        .field("left")
        .filter(|l| l.kind() == "identifier")?
        .text();
    if init.field("right")?.text() != "[]" {
        return None;
    }
    let body_stmt = single_body_stmt(&loop_node.field("body")?)?;
    let app_call = body_stmt
        .named_children()
        .next()
        .filter(|n| body_stmt.kind() == "expression_statement" && n.kind() == "call")?;
    let (Some(app_obj), app_attr) = split_callee(&app_call.field("function")?)? else {
        return None;
    };
    if app_obj != rows_var || app_attr != "append" {
        return None;
    }
    let (app_pos, app_kw) = call_args(&app_call)?;
    if !app_kw.is_empty() || app_pos.len() != 1 {
        return None;
    }
    let next_stmt = loop_node.next()?;
    let scope = enclosing_def_or_class(loop_node).unwrap_or_else(|| loop_node.root().root());
    if count_identifier_uses(&scope, &rows_var) != 3 {
        return None;
    }
    let df_call = next_stmt.dfs().find(|n| {
        n.kind() == "call"
            && n.field("function")
                .is_some_and(|f| matches!(f.text().as_ref(), "pd.DataFrame" | "pandas.DataFrame"))
            && call_args(n).is_some_and(|(p, _)| p.first().is_some_and(|a| a.text() == rows_var))
    })?;
    let pairs = extract_groupby_agg_pairs(&app_pos[0], &df_call)?;
    let agg_expr = build_named_agg_expr(
        &df_text,
        &gb_key_text,
        &gb_key_lit,
        &key_var,
        &part_var,
        &pairs,
    )?;
    Some(vec![
        Replacement {
            range: full_stmt_removal_range(source, &prev_stmt)?,
            text: String::new(),
        },
        Replacement {
            range: full_stmt_removal_range(source, loop_node)?,
            text: String::new(),
        },
        Replacement {
            range: df_call.range(),
            text: agg_expr,
        },
    ])
}

fn extract_groupby_loop_header(
    loop_node: &Node<'_>,
) -> Option<(String, String, String, String, String)> {
    let vars: Vec<Node<'_>> = loop_node.field("left")?.named_children().collect();
    if vars.len() != 2 || vars[0].kind() != "identifier" || vars[1].kind() != "identifier" {
        return None;
    }
    let gb_call = loop_node.field("right").filter(|r| r.kind() == "call")?;
    let (Some(df_text), gb_attr) = split_callee(&gb_call.field("function")?)? else {
        return None;
    };
    if gb_attr != "groupby" {
        return None;
    }
    let (gb_pos, gb_kw) = call_args(&gb_call)?;
    if gb_pos.len() != 1 || !gb_kw.is_empty() {
        return None;
    }
    let gb_key_lit = python_string_literal(&gb_pos[0])?;
    Some((
        vars[0].text().into_owned(),
        vars[1].text().into_owned(),
        df_text,
        gb_pos[0].text().into_owned(),
        gb_key_lit,
    ))
}

fn extract_groupby_agg_pairs<'t>(
    record: &Node<'t>,
    df_call: &Node<'t>,
) -> Option<Vec<(String, Node<'t>)>> {
    if record.kind() == "dictionary" {
        let mut pairs = Vec::new();
        for p in record.named_children() {
            if p.kind() != "pair" {
                return None;
            }
            pairs.push((python_string_literal(&p.field("key")?)?, p.field("value")?));
        }
        return Some(pairs);
    }
    if !matches!(record.kind().as_ref(), "tuple" | "list") {
        return None;
    }
    let (_, df_kw) = call_args(df_call)?;
    let cols_node =
        find_kw(&df_kw, "columns").filter(|c| matches!(c.kind().as_ref(), "list" | "tuple"))?;
    let col_names: Option<Vec<String>> = cols_node
        .named_children()
        .map(|n| python_string_literal(&n))
        .collect();
    let col_names = col_names?;
    let vals: Vec<Node<'t>> = record.named_children().collect();
    if col_names.len() != vals.len() {
        return None;
    }
    Some(col_names.into_iter().zip(vals).collect())
}

fn build_named_agg_expr(
    df_text: &str,
    gb_key_expr: &str,
    gb_key_lit: &str,
    key_var: &str,
    part_var: &str,
    pairs: &[(String, Node<'_>)],
) -> Option<String> {
    // as_index=False always includes the key as the first output column.
    if pairs.first()?.1.text() != key_var {
        return None;
    }
    let mut first_agg_col: Option<String> = None;
    let mut parsed: Vec<(String, Option<String>, String)> = Vec::new();
    let mut key_rename: Option<String> = None;
    for (out_name, expr) in pairs {
        if expr.text() == key_var {
            if out_name != gb_key_lit {
                key_rename = Some(out_name.clone());
            }
            continue;
        }
        if !is_valid_py_ident(out_name) {
            return None;
        }
        if expr.kind() == "call"
            && expr.field("function").is_some_and(|f| f.text() == "len")
            && call_args(expr)
                .is_some_and(|(p, k)| k.is_empty() && p.len() == 1 && p[0].text() == part_var)
        {
            parsed.push((out_name.clone(), None, "size".to_owned()));
            continue;
        }
        if expr.kind() == "call"
            && let Some(func) = expr.field("function").filter(|f| f.kind() == "attribute")
            && let Some(red) = func.field("attribute").map(|a| a.text().into_owned())
            && is_pandas_reduction(&red)
            && call_args(expr).is_some_and(|(p, k)| p.is_empty() && k.is_empty())
            && let Some(sub) = func.field("object").filter(|o| o.kind() == "subscript")
            && sub.field("value").is_some_and(|v| v.text() == part_var)
        {
            let col_text = sub.field("subscript")?.text().into_owned();
            if first_agg_col.is_none() {
                first_agg_col = Some(col_text.clone());
            }
            parsed.push((out_name.clone(), Some(col_text), red));
            continue;
        }
        return None;
    }
    if parsed.is_empty() {
        return None;
    }
    let fallback_col = first_agg_col.unwrap_or_else(|| gb_key_expr.to_owned());
    let agg_items: Vec<String> = parsed
        .into_iter()
        .map(|(name, col, red)| {
            let c = col.unwrap_or_else(|| fallback_col.clone());
            format!("{name}=({c}, \"{red}\")")
        })
        .collect();
    let rename_suffix = match key_rename {
        Some(new_k) => format!(".rename(columns={{{gb_key_expr}: \"{new_k}\"}})"),
        None => String::new(),
    };
    Some(format!(
        "{df_text}.groupby({gb_key_expr}, as_index=False).agg({}){rename_suffix}",
        agg_items.join(", ")
    ))
}

fn is_np_where_call(node: &Node<'_>) -> bool {
    node.kind() == "call"
        && node
            .field("function")
            .is_some_and(|f| matches!(f.text().as_ref(), "np.where" | "numpy.where"))
}

pub(super) fn pandas_nested_np_where(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
) -> Option<Vec<Replacement>> {
    let call: &Node<'_> = matched;
    if !is_np_where_call(call) {
        return None;
    }
    if call
        .parent()
        .filter(|p| p.kind() == "argument_list")
        .and_then(|a| a.parent())
        .is_some_and(|p| is_np_where_call(&p))
    {
        return None;
    }
    let (Some(np_alias), _) = split_callee(&call.field("function")?)? else {
        return None;
    };
    let mut conds = Vec::new();
    let mut choices = Vec::new();
    let mut current = call.clone();
    let default_val = loop {
        let (pos, kw) = call_args(&current)?;
        if !kw.is_empty() || pos.len() != 3 {
            return None;
        }
        if is_np_where_call(&pos[1]) {
            return None;
        }
        conds.push(pos[0].text().into_owned());
        choices.push(pos[1].text().into_owned());
        if is_np_where_call(&pos[2]) {
            current = pos[2].clone();
        } else {
            break pos[2].text().into_owned();
        }
    };
    if conds.len() < 2 {
        return None;
    }
    Some(vec![Replacement {
        range: call.range(),
        text: format!(
            "{np_alias}.select([{}], [{}], default={default_val})",
            conds.join(", "),
            choices.join(", ")
        ),
    }])
}

fn extract_reassign_method_step(stmt: &Node<'_>, df_name: &str, source: &str) -> Option<String> {
    if stmt.kind() != "expression_statement" {
        return None;
    }
    let assign = stmt
        .named_children()
        .next()
        .filter(|n| n.kind() == "assignment")?;
    if assign.field("left")?.text() != df_name {
        return None;
    }
    let rhs = assign.field("right").filter(|r| r.kind() == "call")?;
    let func = rhs.field("function").filter(|f| f.kind() == "attribute")?;
    if func.field("object")?.text() != df_name {
        return None;
    }
    if count_identifier_uses(&rhs.field("arguments")?, df_name) > 0 {
        return None;
    }
    let attr = func.field("attribute")?;
    Some(format!(".{}", &source[attr.range().start..rhs.range().end]))
}

pub(super) fn pandas_reassign_ladder(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
) -> Option<Vec<Replacement>> {
    rewrite_df_ladder(matched, source, |stmt, df_name| {
        extract_reassign_method_step(stmt, df_name, source)
    })
}

pub(super) fn pandas_groupby_apply_key(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
) -> Option<Vec<Replacement>> {
    let apply_call: &Node<'_> = matched;
    if apply_call.kind() != "call" {
        return None;
    }
    let apply_fn = apply_call
        .field("function")
        .filter(|f| f.kind() == "attribute")?;
    let gb_call = apply_fn.field("object").filter(|o| o.kind() == "call")?;
    let (gb_pos, _) = call_args(&gb_call)?;
    let by_node = gb_pos.first()?;
    let keys: Vec<String> = if let Some(single) = python_string_literal(by_node) {
        vec![single]
    } else if matches!(by_node.kind().as_ref(), "list" | "tuple") {
        let parsed: Option<Vec<String>> = by_node
            .named_children()
            .map(|n| python_string_literal(&n))
            .collect();
        parsed?
    } else {
        return None;
    };
    let (apply_pos, _) = call_args(apply_call)?;
    let lambda = apply_pos.iter().find(|n| n.kind() == "lambda")?;
    let lambda_params = lambda.field("parameters")?;
    let mut param_iter = lambda_params.named_children();
    let g_param = param_iter
        .next()
        .filter(|p| p.kind() == "identifier")?
        .text();
    if param_iter.next().is_some() {
        return None;
    }
    let mut edits = Vec::new();
    for node in lambda.field("body")?.dfs() {
        let Some(base_sub) = extract_key_lookup_base(&node) else {
            continue;
        };
        if base_sub.kind() != "subscript"
            || base_sub.field("value").is_none_or(|v| v.text() != g_param)
        {
            continue;
        }
        let Some(col_key) = base_sub
            .field("subscript")
            .and_then(|s| python_string_literal(&s))
        else {
            continue;
        };
        let Some(idx) = keys.iter().position(|k| *k == col_key) else {
            continue;
        };
        let repl = if keys.len() == 1 {
            format!("{g_param}.name")
        } else {
            format!("{g_param}.name[{idx}]")
        };
        edits.push(Replacement {
            range: node.range(),
            text: repl,
        });
    }
    if edits.is_empty() { None } else { Some(edits) }
}

fn extract_key_lookup_base<'t>(node: &Node<'t>) -> Option<Node<'t>> {
    if node.kind() != "subscript" || node.field("subscript")?.text() != "0" {
        return None;
    }
    let target = node.field("value")?;
    match target.kind().as_ref() {
        "attribute" => {
            let attr = target.field("attribute")?.text();
            matches!(attr.as_ref(), "iloc" | "iat" | "values")
                .then(|| target.field("object"))
                .flatten()
        }
        "call" => {
            let fn_node = target
                .field("function")
                .filter(|f| f.kind() == "attribute")?;
            let attr = fn_node.field("attribute")?.text();
            let (p, k) = call_args(&target)?;
            (matches!(attr.as_ref(), "to_numpy" | "unique") && p.is_empty() && k.is_empty())
                .then(|| fn_node.field("object"))
                .flatten()
        }
        _ => None,
    }
}

fn translate_pure_arith(
    node: &Node<'_>,
    source: &str,
    resolve: &impl Fn(&Node<'_>) -> Option<String>,
    forbidden: &[&str],
) -> Option<String> {
    if let Some(mapped) = resolve(node) {
        return Some(mapped);
    }
    match node.kind().as_ref() {
        "parenthesized_expression" => {
            let inner = node.named_children().next()?;
            Some(format!(
                "({})",
                translate_pure_arith(&inner, source, resolve, forbidden)?
            ))
        }
        "binary_operator" => {
            let left = node.field("left")?;
            let right = node.field("right")?;
            let op = source[left.range().end..right.range().start].trim();
            if !matches!(
                op,
                "+" | "-" | "*" | "/" | "//" | "%" | "**" | "&" | "|" | "^"
            ) {
                return None;
            }
            let l = translate_pure_arith(&left, source, resolve, forbidden)?;
            let r = translate_pure_arith(&right, source, resolve, forbidden)?;
            Some(format!("{l} {op} {r}"))
        }
        "unary_operator" => {
            let arg = node.field("argument")?;
            let op = source[node.range().start..arg.range().start].trim();
            if !matches!(op, "+" | "-" | "~") {
                return None;
            }
            let inner = translate_pure_arith(&arg, source, resolve, forbidden)?;
            Some(format!("{op}{inner}"))
        }
        "comparison_operator" => {
            let parts: Vec<Node<'_>> = node.named_children().collect();
            if parts.len() != 2 {
                return None;
            }
            let op = source[parts[0].range().end..parts[1].range().start].trim();
            if !matches!(op, "==" | "!=" | "<" | "<=" | ">" | ">=") {
                return None;
            }
            let l = translate_pure_arith(&parts[0], source, resolve, forbidden)?;
            let r = translate_pure_arith(&parts[1], source, resolve, forbidden)?;
            Some(format!("{l} {op} {r}"))
        }
        "integer" | "float" | "true" | "false" | "string" => Some(node.text().into_owned()),
        "identifier" => {
            let name = node.text();
            if forbidden.contains(&name.as_ref()) {
                return None;
            }
            Some(name.into_owned())
        }
        "call" => {
            let fn_text = node.field("function")?.text();
            if fn_text != "abs" && !fn_text.starts_with("np.") && !fn_text.starts_with("numpy.") {
                return None;
            }
            let (pos, kw) = call_args(node)?;
            if !kw.is_empty() {
                return None;
            }
            let args: Option<Vec<String>> = pos
                .iter()
                .map(|a| translate_pure_arith(a, source, resolve, forbidden))
                .collect();
            Some(format!("{fn_text}({})", args?.join(", ")))
        }
        _ => None,
    }
}

fn wrap_for_method(expr: &str) -> String {
    if expr.contains(' ') {
        format!("({expr})")
    } else {
        expr.to_owned()
    }
}

fn rewrite_vectorized_loop_or_comp(
    container: &Node<'_>,
    source: &str,
    resolve: &impl Fn(&Node<'_>) -> Option<String>,
    forbidden: &[&str],
) -> Option<Vec<Replacement>> {
    match container.kind().as_ref() {
        "list_comprehension" => {
            if container.named_children().any(|n| n.kind() == "if_clause") {
                return None;
            }
            let vec_expr =
                translate_pure_arith(&container.field("body")?, source, resolve, forbidden)?;
            Some(vec![Replacement {
                range: container.range(),
                text: format!("{}.tolist()", wrap_for_method(&vec_expr)),
            }])
        }
        "generator_expression" => {
            if container.named_children().any(|n| n.kind() == "if_clause") {
                return None;
            }
            let parent = container.parent()?;
            let sum_call = if parent.kind() == "call" {
                parent
            } else if parent.kind() == "argument_list" {
                parent.parent()?
            } else {
                return None;
            };
            if sum_call.kind() != "call"
                || sum_call.field("function").is_none_or(|f| f.text() != "sum")
            {
                return None;
            }
            let vec_expr =
                translate_pure_arith(&container.field("body")?, source, resolve, forbidden)?;
            Some(vec![Replacement {
                range: sum_call.range(),
                text: format!("{}.sum()", wrap_for_method(&vec_expr)),
            }])
        }
        "for_statement" => {
            let stmt = single_body_stmt(&container.field("body")?)?;
            if stmt.kind() != "expression_statement" {
                return None;
            }
            let inner = stmt.named_children().next()?;
            if inner.kind() == "augmented_assignment" {
                let lhs = inner.field("left")?;
                let rhs = inner.field("right")?;
                let op = source[lhs.range().end..rhs.range().start].trim();
                if op != "+=" {
                    return None;
                }
                let vec_expr = translate_pure_arith(&rhs, source, resolve, forbidden)?;
                return Some(vec![Replacement {
                    range: container.range(),
                    text: format!("{} += {}.sum()", lhs.text(), wrap_for_method(&vec_expr)),
                }]);
            }
            if inner.kind() == "call"
                && let Some((Some(out), attr)) =
                    inner.field("function").and_then(|f| split_callee(&f))
                && attr == "append"
            {
                let (pos, kw) = call_args(&inner)?;
                if !kw.is_empty() || pos.len() != 1 {
                    return None;
                }
                let vec_expr = translate_pure_arith(&pos[0], source, resolve, forbidden)?;
                return Some(vec![Replacement {
                    range: container.range(),
                    text: format!("{out}.extend({}.tolist())", wrap_for_method(&vec_expr)),
                }]);
            }
            None
        }
        _ => None,
    }
}

pub(super) fn pandas_index_loop(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let container: &Node<'_> = matched;
    let (label_var, iter_expr) = if container.kind() == "for_statement" {
        (
            container
                .field("left")
                .filter(|l| l.kind() == "identifier")?
                .text()
                .into_owned(),
            container.field("right")?,
        )
    } else {
        let mut clauses = container
            .named_children()
            .filter(|n| matches!(n.kind().as_ref(), "for_in_clause" | "if_clause"));
        let clause = clauses.next().filter(|c| c.kind() == "for_in_clause")?;
        if clauses.next().is_some() {
            return None;
        }
        (
            clause
                .field("left")
                .filter(|l| l.kind() == "identifier")?
                .text()
                .into_owned(),
            clause.field("right")?,
        )
    };
    if iter_expr.kind() != "attribute" || iter_expr.field("attribute")?.text() != "index" {
        return None;
    }
    let df_text = iter_expr.field("object")?.text().into_owned();
    let resolve = |n: &Node<'_>| -> Option<String> {
        if n.kind() != "subscript" {
            return None;
        }
        let val = n.field("value")?;
        let subs: Vec<Node<'_>> = n.field_children("subscript").collect();
        if subs.len() == 2
            && subs[0].text() == label_var
            && val.kind() == "attribute"
            && val.field("object").is_some_and(|o| o.text() == df_text)
            && val
                .field("attribute")
                .is_some_and(|a| matches!(a.text().as_ref(), "loc" | "at"))
        {
            return Some(format!("{df_text}[{}]", subs[1].text()));
        }
        if subs.len() == 1
            && subs[0].text() == label_var
            && val.kind() == "subscript"
            && val.field("value").is_some_and(|v| v.text() == df_text)
        {
            return Some(val.text().into_owned());
        }
        None
    };
    if container.kind() == "for_statement"
        && let Some(stmt) = single_body_stmt(&container.field("body")?)
        && stmt.kind() == "expression_statement"
        && let Some(assign) = stmt
            .named_children()
            .next()
            .filter(|n| n.kind() == "assignment")
        && let Some(lhs_col) = resolve(&assign.field("left")?)
    {
        let rhs_vec =
            translate_pure_arith(&assign.field("right")?, source, &resolve, &[&label_var])?;
        return Some(vec![Replacement {
            range: container.range(),
            text: format!("{lhs_col} = {rhs_vec}"),
        }]);
    }
    rewrite_vectorized_loop_or_comp(container, source, &resolve, &[&label_var])
}

pub(super) fn pandas_named_agg_lambda(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let lambda: &Node<'_> = matched;
    if lambda.kind() != "lambda" {
        return None;
    }
    let lambda_params = lambda.field("parameters")?;
    let mut p_iter = lambda_params.named_children();
    let param = p_iter
        .next()
        .filter(|p| p.kind() == "identifier")?
        .text()
        .into_owned();
    if p_iter.next().is_some() {
        return None;
    }
    let body = lambda.field("body").filter(|b| b.kind() == "call")?;
    let (b_pos, b_kw) = call_args(&body)?;
    if !b_pos.is_empty() || !b_kw.is_empty() {
        return None;
    }
    let b_fn = body.field("function").filter(|f| f.kind() == "attribute")?;
    let red = b_fn.field("attribute")?.text();
    if !is_pandas_reduction(&red) {
        return None;
    }
    let receiver = b_fn.field("object")?;
    if receiver.kind() == "identifier" && receiver.text() == param {
        return Some(vec![Replacement {
            range: lambda.range(),
            text: format!("\"{red}\""),
        }]);
    }
    hoist_named_agg_lambda(lambda, &receiver, &param, &red, source, index)
}

fn hoist_named_agg_lambda(
    lambda: &Node<'_>,
    receiver: &Node<'_>,
    param: &str,
    red: &str,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let tuple = lambda.parent().filter(|p| p.kind() == "tuple")?;
    let tup_items: Vec<Node<'_>> = tuple.named_children().collect();
    if tup_items.len() != 2 || tup_items[1].range() != lambda.range() {
        return None;
    }
    let col_node = &tup_items[0];
    let kwarg = tuple.parent().filter(|p| p.kind() == "keyword_argument")?;
    let out_name = kwarg.field("name")?.text();
    let agg_call = kwarg.parent()?.parent().filter(|p| p.kind() == "call")?;
    let agg_fn = agg_call
        .field("function")
        .filter(|f| f.kind() == "attribute")?;
    let gb_call = agg_fn.field("object").filter(|o| o.kind() == "call")?;
    let gb_fn = gb_call
        .field("function")
        .filter(|f| f.kind() == "attribute")?;
    if gb_fn.field("attribute")?.text() != "groupby" {
        return None;
    }
    let df_node = gb_fn.field("object")?;
    let inner = if receiver.kind() == "parenthesized_expression" {
        receiver.named_children().next()?
    } else {
        receiver.clone()
    };
    let use_lambda = df_node.kind() != "identifier";
    let base_ref = if use_lambda {
        "_d".to_owned()
    } else {
        df_node.text().into_owned()
    };
    let resolve = |n: &Node<'_>| -> Option<String> {
        is_identifier_use(n, param).then(|| format!("{base_ref}[{}]", col_node.text()))
    };
    let hoisted_expr = translate_pure_arith(&inner, source, &resolve, &[param])?;
    let assign_val = if use_lambda {
        format!("lambda _d: {hoisted_expr}")
    } else {
        hoisted_expr
    };
    let tmp_col = fresh_name(index, &format!("_{out_name}"));
    Some(vec![
        Replacement {
            range: df_node.range().end..df_node.range().end,
            text: format!(".assign({tmp_col}={assign_val})"),
        },
        Replacement {
            range: col_node.range(),
            text: format!("\"{tmp_col}\""),
        },
        Replacement {
            range: lambda.range(),
            text: format!("\"{red}\""),
        },
    ])
}

pub(super) fn pandas_numpy_round_trip(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
) -> Option<Vec<Replacement>> {
    let func: &Node<'_> = matched;
    if func.kind() != "function_definition" {
        return None;
    }
    scope_allows_rewrite(func)?;
    let body = func.field("body")?;
    // A derived array can still be indexed positionally after the frame write.
    let mut arrays = BTreeSet::new();
    let mut strip_edits = Vec::new();
    let mut common_df: Option<String> = None;
    for stmt in body.named_children() {
        if stmt.kind() != "expression_statement" {
            continue;
        }
        let Some(assign) = stmt
            .named_children()
            .next()
            .filter(|n| n.kind() == "assignment")
        else {
            continue;
        };
        let Some(lhs) = assign.field("left").filter(|l| l.kind() == "identifier") else {
            continue;
        };
        let Some(rhs) = assign.field("right").filter(|r| r.kind() == "call") else {
            continue;
        };
        let Some(r_fn) = rhs.field("function").filter(|f| f.kind() == "attribute") else {
            continue;
        };
        if r_fn
            .field("attribute")
            .is_none_or(|a| a.text() != "to_numpy")
        {
            continue;
        }
        let Some((pos, kw)) = call_args(&rhs) else {
            continue;
        };
        if !pos.is_empty() || !kw.is_empty() {
            continue;
        }
        let Some(obj) = r_fn.field("object") else {
            continue;
        };
        let Some(root_df) = root_object_ident(&obj) else {
            continue;
        };
        if let Some(prev_df) = &common_df {
            if *prev_df != root_df {
                continue;
            }
        } else {
            common_df = Some(root_df);
        }
        let var = lhs.text();
        if !var_only_used_in_arith(&body, &var, lhs.range()) {
            continue;
        }
        arrays.insert(var.into_owned());
        strip_edits.push(Replacement {
            range: obj.range().end..rhs.range().end,
            text: String::new(),
        });
    }
    if strip_edits.len() < 3 {
        return None;
    }
    for node in body.dfs() {
        if node.kind() == "assignment"
            && let Some(left) = node.field("left").filter(|l| l.kind() == "identifier")
            && node
                .field("right")?
                .dfs()
                .any(|n| n.kind() == "identifier" && arrays.contains(n.text().as_ref()))
        {
            arrays.insert(left.text().into_owned());
        }
        if node.kind() == "subscript" && arrays.contains(node.field("value")?.text().as_ref()) {
            return None;
        }
    }
    Some(strip_edits)
}

fn root_object_ident(node: &Node<'_>) -> Option<String> {
    let mut cur = node.clone();
    loop {
        let next = match cur.kind().as_ref() {
            "identifier" => return Some(cur.text().into_owned()),
            "subscript" => cur.field("value")?,
            "attribute" => cur.field("object")?,
            "call" => cur.field("function")?,
            _ => return None,
        };
        cur = next;
    }
}

fn var_only_used_in_arith(body: &Node<'_>, var: &str, def_range: Range<usize>) -> bool {
    let mut uses = 0usize;
    for node in body.dfs() {
        if !is_identifier_use(&node, var) || node.range() == def_range {
            continue;
        }
        uses += 1;
        let Some(parent) = node.parent() else {
            return false;
        };
        let ok = matches!(
            parent.kind().as_ref(),
            "binary_operator"
                | "unary_operator"
                | "comparison_operator"
                | "parenthesized_expression"
                | "assignment"
        );
        if !ok {
            return false;
        }
    }
    uses > 0
}

pub(super) fn pandas_pickle_hdf_roundtrip(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
) -> Option<Vec<Replacement>> {
    let call: &Node<'_> = matched;
    if call.kind() != "call" {
        return None;
    }
    let func = call.field("function").filter(|f| f.kind() == "attribute")?;
    let attr_name = func.field("attribute")?.text();
    let is_hdf = match attr_name.as_ref() {
        "to_pickle" => false,
        "to_hdf" => true,
        _ => return None,
    };
    let (w_pos, w_kw) = call_args(call)?;
    let path_node = w_pos.first()?;
    let path_text = path_node.text().into_owned();
    let hdf_key = if is_hdf {
        if w_pos.len() > 2 || w_kw.iter().any(|(k, _)| k != "key") {
            return None;
        }
        let key_node = w_pos.get(1).or_else(|| find_kw(&w_kw, "key"))?;
        Some(python_string_literal(key_node)?)
    } else {
        if w_pos.len() != 1 || !w_kw.is_empty() {
            return None;
        }
        None
    };
    let scope = enclosing_def_or_class(call).unwrap_or_else(|| call.root().root());
    scope_allows_rewrite(&scope)?;
    let exts: &[&str] = if is_hdf {
        &[".hdf5", ".hdf", ".h5"]
    } else {
        &[".pickle", ".pkl"]
    };
    let renamed_path = renamed_storage_path_text(path_node, exts);
    let write_obj = func.field("object")?.text();
    let mut edits = vec![Replacement {
        range: call.range(),
        text: format!("{write_obj}.to_parquet({renamed_path})"),
    }];
    if !collect_paired_storage_reads(
        &scope,
        call.range(),
        &path_text,
        &renamed_path,
        hdf_key.as_deref(),
        &mut edits,
    )? {
        return None;
    }
    apply_storage_ext_renames(&scope, path_node, exts, edits)
}

fn renamed_storage_path_text(path_node: &Node<'_>, exts: &[&str]) -> String {
    if let Some(renamed) = replace_literal_ext(path_node, exts, ".parquet") {
        return renamed;
    }
    if path_node.kind() == "identifier" {
        return path_node.text().into_owned();
    }
    let mut sub_edits: Vec<(Range<usize>, String)> = path_node
        .dfs()
        .filter_map(|lit| {
            replace_literal_ext(&lit, exts, ".parquet").map(|renamed| (lit.range(), renamed))
        })
        .collect();
    if sub_edits.is_empty() {
        return path_node.text().into_owned();
    }
    sub_edits.sort_by_key(|(r, _)| (r.start, r.end));
    if sub_edits.windows(2).any(|w| w[0].0.end > w[1].0.start) {
        return path_node.text().into_owned();
    }
    let full_src = path_node.root().source();
    replace_ranges(full_src, path_node.range(), &sub_edits)
}

fn collect_paired_storage_reads(
    scope: &Node<'_>,
    write_range: Range<usize>,
    path_text: &str,
    renamed_path: &str,
    hdf_key: Option<&str>,
    edits: &mut Vec<Replacement>,
) -> Option<bool> {
    let expected_read = if hdf_key.is_some() {
        "read_hdf"
    } else {
        "read_pickle"
    };
    let mut found_read = false;
    for node in scope.dfs() {
        if node.kind() != "call" || node.range() == write_range {
            continue;
        }
        let Some(f) = node.field("function").filter(|n| n.kind() == "attribute") else {
            continue;
        };
        let Some(a) = f.field("attribute") else {
            continue;
        };
        if hdf_key.is_some() && a.text() == "to_hdf" {
            let (p, k) = call_args(&node)?;
            if p.first().is_some_and(|x| x.text() == path_text) {
                let other_key = p
                    .get(1)
                    .or_else(|| find_kw(&k, "key"))
                    .and_then(|n| python_string_literal(n));
                if other_key.as_deref() != hdf_key {
                    return None;
                }
            }
        }
        if a.text() != expected_read {
            continue;
        }
        let (r_pos, r_kw) = call_args(&node)?;
        if r_pos.first().is_none_or(|p| p.text() != path_text) {
            continue;
        }
        if let Some(expected_k) = hdf_key {
            if r_pos.len() > 2 || r_kw.iter().any(|(k, _)| k != "key") {
                return None;
            }
            let r_key = r_pos
                .get(1)
                .or_else(|| find_kw(&r_kw, "key"))
                .and_then(|n| python_string_literal(n));
            if r_key.as_deref() != Some(expected_k) {
                return None;
            }
        } else if r_pos.len() != 1 || !r_kw.is_empty() {
            return None;
        }
        found_read = true;
        let pd_obj = f.field("object")?.text();
        edits.push(Replacement {
            range: node.range(),
            text: format!("{pd_obj}.read_parquet({renamed_path})"),
        });
    }
    Some(found_read)
}

fn apply_storage_ext_renames(
    scope: &Node<'_>,
    path_node: &Node<'_>,
    exts: &[&str],
    mut edits: Vec<Replacement>,
) -> Option<Vec<Replacement>> {
    let mut ext_edits = Vec::new();
    rename_scope_path_ext(scope, path_node, exts, ".parquet", &mut ext_edits);
    let call_ranges: Vec<Range<usize>> = edits.iter().map(|e| e.range.clone()).collect();
    for ext_edit in ext_edits {
        if !call_ranges
            .iter()
            .any(|r| r.start <= ext_edit.range.start && ext_edit.range.end <= r.end)
        {
            edits.push(ext_edit);
        }
    }
    dedup_replacements(edits)
}

pub(super) fn pandas_query_string(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let call: &Node<'_> = matched;
    if call.kind() != "call" {
        return None;
    }
    let (pos, kw) = call_args(call)?;
    if !kw.is_empty() || pos.len() != 1 {
        return None;
    }
    let query_text = python_string_literal(&pos[0])?;
    if query_text.contains('@') || query_text.contains('`') {
        return None;
    }
    let parsed = parse(&query_text);
    let root = parsed.root();
    if root.dfs().any(|n| n.is_error() || n.is_missing()) {
        return None;
    }
    let mut stmts = root.named_children();
    let first = stmts
        .next()
        .filter(|n| n.kind() == "expression_statement")?;
    if stmts.next().is_some() {
        return None;
    }
    let expr = first.named_children().next()?;
    let pd_alias = module_alias(index, "pandas", "pd");
    let translated = translate_query_expr(&expr, &query_text, &pd_alias)?;
    let df_expr = call.field("function")?.field("object")?.text();
    Some(vec![Replacement {
        range: call.range(),
        text: format!("{df_expr}.loc[{translated}]"),
    }])
}

fn translate_query_expr(node: &Node<'_>, query_src: &str, pd_alias: &str) -> Option<String> {
    match node.kind().as_ref() {
        "parenthesized_expression"
        | "boolean_operator"
        | "not_operator"
        | "comparison_operator" => {
            let recurse = |n: &Node<'_>| translate_query_expr(n, query_src, pd_alias);
            translate_boolean_expr(node, query_src, &recurse, &recurse)
        }
        "binary_operator" => {
            let left = node.field("left")?;
            let right = node.field("right")?;
            let op = query_src[left.range().end..right.range().start].trim();
            if !matches!(
                op,
                "+" | "-" | "*" | "/" | "//" | "%" | "**" | "&" | "|" | "^"
            ) {
                return None;
            }
            let l = translate_query_expr(&left, query_src, pd_alias)?;
            let r = translate_query_expr(&right, query_src, pd_alias)?;
            Some(format!("{l} {op} {r}"))
        }
        "unary_operator" => {
            let arg = node.field("argument")?;
            let op = query_src[node.range().start..arg.range().start].trim();
            if !matches!(op, "+" | "-" | "~") {
                return None;
            }
            let inner = translate_query_expr(&arg, query_src, pd_alias)?;
            Some(format!("{op}{inner}"))
        }
        "identifier" => {
            let name = node.text();
            if matches!(name.as_ref(), "True" | "False" | "None") {
                Some(name.into_owned())
            } else {
                Some(format!("{pd_alias}.col(\"{name}\")"))
            }
        }
        "integer" | "float" | "string" | "true" | "false" | "none" | "list" | "tuple" => {
            Some(node.text().into_owned())
        }
        _ => None,
    }
}

pub(super) fn pandas_read_csv_converters(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let call: &Node<'_> = matched;
    if call.kind() != "call" {
        return None;
    }
    let args = call.field("arguments")?;
    let conv_kw = args.named_children().find(|a| {
        a.kind() == "keyword_argument" && a.field("name").is_some_and(|n| n.text() == "converters")
    })?;
    let has_dtype = args.named_children().any(|a| {
        a.kind() == "keyword_argument" && a.field("name").is_some_and(|n| n.text() == "dtype")
    });
    let dict = conv_kw
        .field("value")
        .filter(|v| v.kind() == "dictionary")?;
    let mut dtype_entries = Vec::new();
    let mut str_assigns = Vec::new();
    for pair in dict.named_children() {
        if pair.kind() != "pair" {
            return None;
        }
        let key_node = pair.field("key")?;
        let col_name = python_string_literal(&key_node)?;
        let val = pair.field("value")?;
        let val_text = val.text();
        if is_scalar_dtype_expr(&val_text) {
            dtype_entries.push(format!("{}: {val_text}", key_node.text()));
        } else {
            // Moving string cleanup past inference can turn codes into numbers.
            let dtype = keyword_arg(call, "dtype")?;
            if !matches!(dtype.text().as_ref(), "str" | "object") {
                return None;
            }
            let method = extract_str_converter(&val)?;
            if !is_valid_py_ident(&col_name) {
                return None;
            }
            str_assigns.push(format!(
                "{col_name}=lambda d: d[{}].str.{method}",
                key_node.text()
            ));
        }
    }
    if dtype_entries.is_empty() && str_assigns.is_empty() {
        return None;
    }
    if !dtype_entries.is_empty() && has_dtype {
        return None;
    }
    let mut edits = Vec::new();
    if dtype_entries.is_empty() {
        edits.push(delete_kwarg_edit(&args, &conv_kw, source)?);
    } else {
        edits.push(Replacement {
            range: conv_kw.range(),
            text: format!("dtype={{{}}}", dtype_entries.join(", ")),
        });
    }
    if !str_assigns.is_empty() {
        edits.push(Replacement {
            range: call.range().end..call.range().end,
            text: format!(".assign({})", str_assigns.join(", ")),
        });
    }
    Some(edits)
}

fn is_scalar_dtype_expr(text: &str) -> bool {
    if matches!(text, "int" | "float" | "str" | "bool") {
        return true;
    }
    let rest = text
        .strip_prefix("np.")
        .or_else(|| text.strip_prefix("numpy."));
    matches!(
        rest,
        Some(
            "int8"
                | "int16"
                | "int32"
                | "int64"
                | "uint8"
                | "uint16"
                | "uint32"
                | "uint64"
                | "float16"
                | "float32"
                | "float64"
                | "bool_"
                | "str_"
        )
    )
}

fn extract_str_converter(node: &Node<'_>) -> Option<String> {
    let text = node.text();
    if let Some(m) = text.strip_prefix("str.")
        && matches!(
            m,
            "strip"
                | "lstrip"
                | "rstrip"
                | "lower"
                | "upper"
                | "title"
                | "capitalize"
                | "casefold"
                | "swapcase"
        )
    {
        return Some(format!("{m}()"));
    }
    if node.kind() == "lambda" {
        let params = node.field("parameters")?;
        let mut iter = params.named_children();
        let p = iter.next().filter(|n| n.kind() == "identifier")?.text();
        if iter.next().is_some() {
            return None;
        }
        let body = node.field("body").filter(|b| b.kind() == "call")?;
        let fn_attr = body.field("function").filter(|f| f.kind() == "attribute")?;
        if fn_attr.field("object")?.text() != p {
            return None;
        }
        let m = fn_attr.field("attribute")?.text();
        let args = body.field("arguments")?;
        if matches!(
            m.as_ref(),
            "strip"
                | "lstrip"
                | "rstrip"
                | "lower"
                | "upper"
                | "title"
                | "capitalize"
                | "casefold"
                | "swapcase"
        ) && count_identifier_uses(&args, &p) == 0
        {
            return Some(format!("{m}{}", args.text()));
        }
    }
    None
}

fn delete_kwarg_edit(args: &Node<'_>, kw: &Node<'_>, source: &str) -> Option<Replacement> {
    let all_args = non_comment_children(args);
    let idx = all_args.iter().position(|n| n.range() == kw.range())?;
    delete_delimited_span(args, &all_args, idx, idx, source)
}

pub(super) fn pandas_repeat_rows_cross_merge(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let pd_alias = module_alias(index, "pandas", "pd");
    if let Some((frame_name, n_expr, out_name, stmt1)) = extract_repeat_reset_stmt(matched)
        && let Some(stmt2) = stmt1.next().filter(|n| n.kind() == "expression_statement")
        && let Some(assign2) = stmt2
            .named_children()
            .next()
            .filter(|n| n.kind() == "assignment")
        && let Some(lhs2) = assign2.field("left").filter(|l| l.kind() == "subscript")
        && lhs2.field("value").is_some_and(|v| v.text() == out_name)
        && let Some(col_lit) = lhs2.field("subscript")
        && python_string_literal(&col_lit).is_some()
        && let Some(tile_call) = assign2.field("right").filter(|r| r.kind() == "call")
        && let Some((Some(np_alias), tile_attr)) =
            tile_call.field("function").and_then(|f| split_callee(&f))
        && matches!(np_alias.as_str(), "np" | "numpy")
        && tile_attr == "tile"
        && let Some((t_pos, t_kw)) = call_args(&tile_call)
        && t_kw.is_empty()
        && t_pos.len() == 2
        && (t_pos[0].text() == format!("{np_alias}.arange({n_expr})")
            || t_pos[0].text() == format!("range({n_expr})"))
        && t_pos[1].text() == format!("len({frame_name})")
    {
        return Some(vec![Replacement {
            range: stmt1.range().start..stmt2.range().end,
            text: format!(
                "{out_name} = {frame_name}.merge({pd_alias}.DataFrame({{{}: {np_alias}.arange({n_expr})}}), how=\"cross\")",
                col_lit.text()
            ),
        }]);
    }
    let (frame_name, n_expr) = extract_standalone_repeat_loc(matched)?;
    Some(vec![Replacement {
        range: matched.range(),
        text: format!(
            "{frame_name}.merge({pd_alias}.DataFrame({{\"position\": range({n_expr})}}), how=\"cross\")"
        ),
    }])
}

fn extract_standalone_repeat_loc(sub: &Node<'_>) -> Option<(String, String)> {
    if sub.kind() != "subscript" {
        return None;
    }
    let loc_attr = sub.field("value").filter(|v| v.kind() == "attribute")?;
    if loc_attr.field("attribute")?.text() != "loc" {
        return None;
    }
    let frame_name = loc_attr.field("object")?.text().into_owned();
    let repeat_call = sub.field("subscript").filter(|s| s.kind() == "call")?;
    let rep_fn = repeat_call
        .field("function")
        .filter(|f| f.kind() == "attribute")?;
    if rep_fn.field("attribute")?.text() != "repeat" {
        return None;
    }
    let idx_attr = rep_fn.field("object").filter(|o| o.kind() == "attribute")?;
    if idx_attr.field("attribute")?.text() != "index"
        || idx_attr.field("object")?.text() != frame_name
    {
        return None;
    }
    let (rep_pos, rep_kw) = call_args(&repeat_call)?;
    if !rep_kw.is_empty()
        || rep_pos.len() != 1
        || !matches!(rep_pos[0].kind().as_ref(), "integer" | "identifier")
    {
        return None;
    }
    Some((frame_name, rep_pos[0].text().into_owned()))
}

fn extract_repeat_reset_stmt<'t>(sub: &Node<'t>) -> Option<(String, String, String, Node<'t>)> {
    if sub.kind() != "subscript" {
        return None;
    }
    let loc_attr = sub.field("value").filter(|v| v.kind() == "attribute")?;
    if loc_attr.field("attribute")?.text() != "loc" {
        return None;
    }
    let frame_name = loc_attr.field("object")?.text().into_owned();
    let repeat_call = sub.field("subscript").filter(|s| s.kind() == "call")?;
    let rep_fn = repeat_call
        .field("function")
        .filter(|f| f.kind() == "attribute")?;
    if rep_fn.field("attribute")?.text() != "repeat" {
        return None;
    }
    let (rep_pos, rep_kw) = call_args(&repeat_call)?;
    if !rep_kw.is_empty() || rep_pos.len() != 1 {
        return None;
    }
    let n_expr = rep_pos[0].text().into_owned();
    let reset_attr = sub.parent().filter(|p| p.kind() == "attribute")?;
    if reset_attr.field("attribute")?.text() != "reset_index" {
        return None;
    }
    let reset_call = reset_attr.parent().filter(|p| p.kind() == "call")?;
    let (reset_pos, reset_kw) = call_args(&reset_call)?;
    if !reset_pos.is_empty() || find_kw(&reset_kw, "drop").is_none_or(|v| v.text() != "True") {
        return None;
    }
    let assign1 = reset_call.parent().filter(|p| p.kind() == "assignment")?;
    let out_name = assign1
        .field("left")
        .filter(|l| l.kind() == "identifier")?
        .text()
        .into_owned();
    let stmt1 = assign1
        .parent()
        .filter(|p| p.kind() == "expression_statement")?;
    Some((frame_name, n_expr, out_name, stmt1))
}

enum RowIterKind {
    Iterrows { idx_var: String, row_var: String },
    Itertuples { row_var: String },
    Records { row_var: String },
    RangeLen { idx_var: String },
}

fn loop_container_from_parent<'t>(parent: &Node<'t>) -> Option<(Node<'t>, Node<'t>)> {
    match parent.kind().as_ref() {
        "for_statement" => Some((parent.clone(), parent.field("left")?)),
        "for_in_clause" => {
            let comp = parent.parent()?;
            if comp
                .named_children()
                .filter(|c| c.kind() == "for_in_clause")
                .count()
                != 1
            {
                return None;
            }
            Some((comp, parent.field("left")?))
        }
        _ => None,
    }
}

pub(super) fn pandas_row_loop(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let node: &Node<'_> = matched;
    let (container, left, right) = if node.kind() == "for_statement" {
        (node.clone(), node.field("left")?, node.field("right")?)
    } else {
        let parent = node.parent()?;
        let (container, left) = loop_container_from_parent(&parent)?;
        (container, left, parent.field("right")?)
    };
    let (df_text, kind) = classify_row_iter(&left, &right)?;
    // iterrows promotes each row to a common dtype. Series.sum also skips
    // missing values and cannot preserve Python sum's start argument.
    if matches!(kind, RowIterKind::Iterrows { .. }) || container.kind() == "generator_expression" {
        return None;
    }
    let forbidden: Vec<String> = match &kind {
        RowIterKind::Iterrows { idx_var, row_var } => vec![idx_var.clone(), row_var.clone()],
        RowIterKind::Itertuples { row_var } | RowIterKind::Records { row_var } => {
            vec![row_var.clone()]
        }
        RowIterKind::RangeLen { idx_var } => vec![idx_var.clone()],
    };
    let forbidden_refs: Vec<&str> = forbidden.iter().map(String::as_str).collect();
    let resolve = |n: &Node<'_>| -> Option<String> { resolve_row_access(n, &df_text, &kind) };
    rewrite_vectorized_loop_or_comp(&container, source, &resolve, &forbidden_refs)
}

fn classify_row_iter(left: &Node<'_>, right: &Node<'_>) -> Option<(String, RowIterKind)> {
    if right.kind() != "call" {
        return None;
    }
    let func = right.field("function")?;
    if func.text() == "range" {
        let (pos, kw) = call_args(right)?;
        if !kw.is_empty() || pos.len() != 1 || pos[0].kind() != "call" {
            return None;
        }
        if pos[0].field("function")?.text() != "len" {
            return None;
        }
        let (l_pos, l_kw) = call_args(&pos[0])?;
        if !l_kw.is_empty() || l_pos.len() != 1 || left.kind() != "identifier" {
            return None;
        }
        return Some((
            l_pos[0].text().into_owned(),
            RowIterKind::RangeLen {
                idx_var: left.text().into_owned(),
            },
        ));
    }
    let (Some(df_text), method) = split_callee(&func)? else {
        return None;
    };
    match method.as_str() {
        "iterrows" => {
            let vars: Vec<Node<'_>> = left.named_children().collect();
            if vars.len() != 2 || vars[0].kind() != "identifier" || vars[1].kind() != "identifier" {
                return None;
            }
            Some((
                df_text,
                RowIterKind::Iterrows {
                    idx_var: vars[0].text().into_owned(),
                    row_var: vars[1].text().into_owned(),
                },
            ))
        }
        "itertuples" => {
            if left.kind() != "identifier" {
                return None;
            }
            Some((
                df_text,
                RowIterKind::Itertuples {
                    row_var: left.text().into_owned(),
                },
            ))
        }
        "to_dict" => {
            if left.kind() != "identifier" {
                return None;
            }
            Some((
                df_text,
                RowIterKind::Records {
                    row_var: left.text().into_owned(),
                },
            ))
        }
        _ => None,
    }
}

fn resolve_row_access(node: &Node<'_>, df_text: &str, kind: &RowIterKind) -> Option<String> {
    match kind {
        RowIterKind::Iterrows { row_var, .. } | RowIterKind::Records { row_var } => {
            if node.kind() == "subscript"
                && node.field("value").is_some_and(|v| v.text() == *row_var)
                && let Some(sub) = node.field("subscript")
                && python_string_literal(&sub).is_some()
            {
                return Some(format!("{df_text}[{}]", sub.text()));
            }
            None
        }
        RowIterKind::Itertuples { row_var } => {
            if node.kind() == "attribute"
                && node.field("object").is_some_and(|o| o.text() == *row_var)
                && let Some(attr) = node.field("attribute")
                && attr.text() != "Index"
            {
                return Some(format!("{df_text}[\"{}\"]", attr.text()));
            }
            None
        }
        RowIterKind::RangeLen { idx_var } => {
            if node.kind() == "subscript"
                && let Some(sub) = node.field("subscript")
                && python_string_literal(&sub).is_some()
                && let Some(val) = node.field("value").filter(|v| v.kind() == "subscript")
                && val.field("subscript").is_some_and(|s| s.text() == *idx_var)
                && let Some(iloc) = val.field("value").filter(|v| v.kind() == "attribute")
                && iloc.field("object").is_some_and(|o| o.text() == df_text)
                && iloc.field("attribute").is_some_and(|a| a.text() == "iloc")
            {
                return Some(format!("{df_text}[{}]", sub.text()));
            }
            if node.kind() == "subscript"
                && node
                    .field("subscript")
                    .is_some_and(|s| s.text() == *idx_var)
                && let Some(val) = node.field("value")
                && let Some(col_sub) = match val.kind().as_ref() {
                    "attribute" if val.field("attribute").is_some_and(|a| a.text() == "iloc") => {
                        val.field("object").filter(|o| o.kind() == "subscript")
                    }
                    "subscript" => Some(val.clone()),
                    _ => None,
                }
                && col_sub.field("value").is_some_and(|v| v.text() == df_text)
                && col_sub
                    .field("subscript")
                    .and_then(|s| python_string_literal(&s))
                    .is_some()
            {
                return Some(col_sub.text().into_owned());
            }
            None
        }
    }
}

pub(super) fn pandas_zip_over_columns(
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let zip_call: &Node<'_> = matched;
    if zip_call.kind() != "call" {
        return None;
    }
    let (pos, kw) = call_args(zip_call)?;
    if pos.is_empty() || kw.iter().any(|(k, _)| k != "strict") {
        return None;
    }
    let parent = zip_call.parent()?;
    let (container, left) = loop_container_from_parent(&parent)?;
    let vars: Vec<Node<'_>> = if left.kind() == "identifier" {
        vec![left]
    } else if matches!(left.kind().as_ref(), "pattern_list" | "tuple_pattern") {
        left.named_children().collect()
    } else {
        return None;
    };
    if vars.len() != pos.len() || vars.iter().any(|v| v.kind() != "identifier") {
        return None;
    }
    let mut binding_map: BTreeMap<String, String> = BTreeMap::new();
    for (v, arg) in vars.iter().zip(pos.iter()) {
        let series_expr = strip_column_array_suffix(arg);
        binding_map.insert(v.text().into_owned(), series_expr);
    }
    let forbidden: Vec<String> = binding_map.keys().cloned().collect();
    let forbidden_refs: Vec<&str> = forbidden.iter().map(String::as_str).collect();
    let resolve = |n: &Node<'_>| -> Option<String> {
        if n.kind() == "identifier"
            && let Some(expr) = binding_map.get(n.text().as_ref())
        {
            return Some(expr.clone());
        }
        None
    };
    rewrite_vectorized_loop_or_comp(&container, source, &resolve, &forbidden_refs)
}

fn strip_column_array_suffix(arg: &Node<'_>) -> String {
    if arg.kind() == "attribute"
        && arg.field("attribute").is_some_and(|a| a.text() == "values")
        && let Some(obj) = arg.field("object")
    {
        return obj.text().into_owned();
    }
    if arg.kind() == "call"
        && let Some(func) = arg.field("function").filter(|f| f.kind() == "attribute")
        && func
            .field("attribute")
            .is_some_and(|a| matches!(a.text().as_ref(), "to_numpy" | "tolist"))
        && call_args(arg).is_some_and(|(p, k)| p.is_empty() && k.is_empty())
        && let Some(obj) = func.field("object")
    {
        return obj.text().into_owned();
    }
    arg.text().into_owned()
}

fn is_direct_groupby_agg(obj: &Node<'_>, var_name: &str) -> bool {
    if obj.kind() != "call" {
        return false;
    }
    let Some(func) = obj.field("function").filter(|f| f.kind() == "attribute") else {
        return false;
    };
    let Some(method) = func.field("attribute") else {
        return false;
    };
    let name = method.text();
    if !is_pandas_reduction(&name)
        && !matches!(
            name.as_ref(),
            "agg" | "aggregate" | "quantile" | "sem" | "skew"
        )
    {
        return false;
    }
    let Some(recv) = func.field("object") else {
        return false;
    };
    if recv.kind() == "identifier" {
        return recv.text() == var_name;
    }
    if recv.kind() == "subscript" {
        return recv
            .field("value")
            .is_some_and(|v| v.kind() == "identifier" && v.text() == var_name);
    }
    false
}

fn collect_groupby_reset_edits(body: &Node<'_>, source: &str, edits: &mut Vec<Replacement>) {
    let mut gb_vars = Vec::new();
    for node in body.dfs() {
        if node.kind() != "assignment" {
            continue;
        }
        let Some(lhs) = node.field("left").filter(|l| l.kind() == "identifier") else {
            continue;
        };
        let Some(rhs) = node.field("right").filter(|r| r.kind() == "call") else {
            continue;
        };
        let Some(func) = rhs.field("function") else {
            continue;
        };
        if leaf_name(&func).as_deref() == Some("groupby")
            && func
                .field("object")
                .is_some_and(|obj| obj.kind() == "identifier")
            && !rhs.text().contains("as_index")
        {
            gb_vars.push((lhs.text().into_owned(), lhs.range(), rhs));
        }
    }
    for (var_name, lhs_range, gb_call) in &gb_vars {
        let mut resets = Vec::new();
        let mut covered = Vec::new();
        for node in body.dfs() {
            if node.kind() != "call" {
                continue;
            }
            let Some(func) = node.field("function").filter(|f| f.kind() == "attribute") else {
                continue;
            };
            if func
                .field("attribute")
                .is_none_or(|a| a.text() != "reset_index")
            {
                continue;
            }
            if call_args(&node).is_none_or(|(p, k)| !p.is_empty() || !k.is_empty()) {
                continue;
            }
            let Some(obj) = func.field("object") else {
                continue;
            };
            if is_direct_groupby_agg(&obj, var_name) {
                covered.push(node.range());
                resets.push((obj.range().end..node.range().end, String::new()));
            }
        }
        let all_uses_covered = body.dfs().all(|n| {
            if n.kind() != "identifier" || n.text() != *var_name || n.range() == *lhs_range {
                return true;
            }
            if n.parent().is_some_and(|p| {
                (p.kind() == "attribute"
                    && p.field("attribute").is_some_and(|a| a.range() == n.range()))
                    || (p.kind() == "keyword_argument"
                        && p.field("name").is_some_and(|k| k.range() == n.range()))
            }) {
                return true;
            }
            covered
                .iter()
                .any(|r| r.start <= n.range().start && n.range().end <= r.end)
        });
        if !resets.is_empty()
            && all_uses_covered
            && let Some(add_as_idx) = insert_kwarg(gb_call, source, "as_index", "False")
        {
            edits.push(add_as_idx);
            for (range, text) in resets {
                edits.push(Replacement { range, text });
            }
        }
    }
}

fn is_drop_only_reset_index(call: &Node<'_>) -> bool {
    let Some((pos, kw)) = call_args(call) else {
        return false;
    };
    pos.is_empty() && kw.len() == 1 && kw[0].0 == "drop" && kw[0].1.kind() == "true"
}

pub(super) fn pandas_repeated_reset_index(
    matched: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    if matched.kind() != "function_definition" {
        return None;
    }
    let body = matched.field("body")?;
    let mut edits = Vec::new();
    collect_groupby_reset_edits(&body, source, &mut edits);
    for node in body.dfs() {
        if node.kind() != "call" {
            continue;
        }
        let Some(func) = node.field("function").filter(|f| f.kind() == "attribute") else {
            continue;
        };
        if func
            .field("attribute")
            .is_none_or(|a| a.text() != "reset_index")
        {
            continue;
        }
        let Some(obj) = func.field("object").filter(|o| o.kind() == "call") else {
            continue;
        };
        let Some(inner_fn) = obj.field("function").and_then(|f| leaf_name(&f)) else {
            continue;
        };
        if matches!(inner_fn.as_str(), "sort_values" | "concat")
            && is_drop_only_reset_index(&node)
            && keyword_arg(&obj, "ignore_index").is_none()
            && let Some(add_ign) = insert_kwarg(&obj, source, "ignore_index", "True")
        {
            edits.push(add_ign);
            edits.push(Replacement {
                range: obj.range().end..node.range().end,
                text: String::new(),
            });
        }
    }
    validate_edits(edits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text_edit::splice;

    fn apply_edits(source: &str, edits: &[Replacement]) -> String {
        let mut sorted: Vec<&Replacement> = edits.iter().collect();
        sorted.sort_by_key(|edit| (edit.range.start, edit.range.end));
        splice(source, &sorted)
    }

    #[test]
    fn repeated_reset_index_checks_outer_reset_index_args_only() {
        let src = "def f(df):\n    a = df.reset_index(drop=True).sort_values(\"x\").reset_index()\n    return a.reset_index()\n";
        let root = parse(src);
        let func = root
            .root()
            .dfs()
            .find(|n| n.kind() == "function_definition")
            .expect("function");
        assert!(pandas_repeated_reset_index(&func, src).is_none());

        let valid = "def f(df):\n    a = df.sort_values(\"x\").reset_index(drop=True)\n    b = a.reset_index()\n    return b.reset_index()\n";
        let root = parse(valid);
        let func = root
            .root()
            .dfs()
            .find(|n| n.kind() == "function_definition")
            .expect("function");
        let edits = pandas_repeated_reset_index(&func, valid).expect("edits");
        let out = apply_edits(valid, &edits);
        assert!(
            out.contains("df.sort_values(\"x\", ignore_index=True)\n"),
            "{out}"
        );

        let extra_arg = "def f(df):\n    df.sort_values(\"x\").reset_index(drop=True, inplace=True)\n    return df.reset_index().reset_index()\n";
        let root = parse(extra_arg);
        let func = root
            .root()
            .dfs()
            .find(|n| n.kind() == "function_definition")
            .expect("function");
        assert!(pandas_repeated_reset_index(&func, extra_arg).is_none());
    }

    #[test]
    fn pickle_hdf_roundtrip_renames_only_path_suffixes() {
        let hdf = "import pandas as pd\n\ndef f(df):\n    df.to_hdf(\"store.hdf5\", key=\"df\")\n    print(\"store.hdf5\")\n    return pd.read_hdf(\"store.hdf5\", key=\"df\")\n";
        let root = parse(hdf);
        let call = root
            .root()
            .dfs()
            .find(|n| n.kind() == "call" && n.text().contains("to_hdf"))
            .expect("to_hdf call");
        let edits = pandas_pickle_hdf_roundtrip(&NodeMatch::from(call)).expect("edits");
        let out = apply_edits(hdf, &edits);
        assert_eq!(
            out,
            "import pandas as pd\n\ndef f(df):\n    df.to_parquet(\"store.parquet\")\n    print(\"store.parquet\")\n    return pd.read_parquet(\"store.parquet\")\n"
        );

        let pkl = "import pandas as pd\n\ndef f(cfg):\n    cfg.pkl.to_pickle(\"dir.pkl/store.pkl\")\n    return pd.read_pickle(\"dir.pkl/store.pkl\")\n";
        let root = parse(pkl);
        let call = root
            .root()
            .dfs()
            .find(|n| n.kind() == "call" && n.text().contains("to_pickle"))
            .expect("to_pickle call");
        let edits = pandas_pickle_hdf_roundtrip(&NodeMatch::from(call)).expect("edits");
        let out = apply_edits(pkl, &edits);
        assert_eq!(
            out,
            "import pandas as pd\n\ndef f(cfg):\n    cfg.pkl.to_parquet(\"dir.pkl/store.parquet\")\n    return pd.read_parquet(\"dir.pkl/store.parquet\")\n"
        );

        let joined = "import pandas as pd\n\ndef f(df, folder):\n    df.to_hdf(folder / \"clean.hdf5\", key=\"k\")\n    return pd.read_hdf(folder / \"clean.hdf5\", key=\"k\")\n";
        let root = parse(joined);
        let call = root
            .root()
            .dfs()
            .find(|n| n.kind() == "call" && n.text().contains("to_hdf"))
            .expect("to_hdf call");
        let edits = pandas_pickle_hdf_roundtrip(&NodeMatch::from(call)).expect("edits");
        let out = apply_edits(joined, &edits);
        assert_eq!(
            out,
            "import pandas as pd\n\ndef f(df, folder):\n    df.to_parquet(folder / \"clean.parquet\")\n    return pd.read_parquet(folder / \"clean.parquet\")\n"
        );
    }

    #[test]
    fn read_csv_converters_preserves_comments_when_deleting_kwarg() {
        let commented =
            "pd.read_csv(\n    path,  # raw dump\n    converters={\"name\": str.strip},\n)\n";
        let root = parse(commented);
        let call = root
            .root()
            .dfs()
            .find(|n| n.kind() == "call")
            .expect("read_csv call");
        assert!(pandas_read_csv_converters(&NodeMatch::from(call), commented).is_none());

        let clean = "pd.read_csv(path, dtype=str, converters={\"name\": str.strip})\n";
        let root = parse(clean);
        let call = root
            .root()
            .dfs()
            .find(|n| n.kind() == "call")
            .expect("read_csv call");
        let edits = pandas_read_csv_converters(&NodeMatch::from(call), clean).expect("edits");
        let out = apply_edits(clean, &edits);
        assert_eq!(
            out,
            "pd.read_csv(path, dtype=str).assign(name=lambda d: d[\"name\"].str.strip())\n"
        );
    }
}
