//! Structural Python autofixes for pandas `DataFrame` and `Series` rules.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use xpd_fix::Edit;
use xpd_fix::build::{CallEditor, call_around};
use xpd_fix::edit::{delete, insert, range_of, replace, text_of};
use xpd_fix::scope::{accepts_new_names, enclosing_scope, indent_of};
use xpd_python::authoring::fresh_name;
use xpd_python::query::{is_bound, is_label, python_string_literal};
use xpd_python::{PyNode, SynField, SynKind, SyntaxView};

use super::common::{
    SplitArgs, block_stmts, callee_leaf, find_binding_in_scope, find_kw, full_stmt_removal_range,
    import_binding, is_identifier_named, is_non_var_identifier, leaf_name, non_comment_children,
    replace_ranges, statement_around, validate_edits,
};

/// The child of `node` with the role `field`, when it is of `kind`.
fn field_of_kind(node: PyNode<'_>, field: SynField, kind: SynKind) -> Option<PyNode<'_>> {
    node.field(field).filter(|child| child.kind() == kind)
}

/// Whether the child of `node` with the role `field` reads exactly `text`.
fn field_reads(node: PyNode<'_>, field: SynField, text: &str) -> bool {
    node.field(field).is_some_and(|child| child.text() == text)
}

/// The `object.name` that `call` calls.
fn attribute_callee(call: PyNode<'_>) -> Option<PyNode<'_>> {
    field_of_kind(call, SynField::Function, SynKind::Attribute)
}

/// The assignment that `statement` consists of.
fn assignment_of(statement: PyNode<'_>) -> Option<PyNode<'_>> {
    if statement.kind() != SynKind::ExpressionStatement {
        return None;
    }
    statement
        .named_children()
        .next()
        .filter(|inner| inner.kind() == SynKind::Assignment)
}

/// The only statement of `body`.
fn single_body_stmt(body: PyNode<'_>) -> Option<PyNode<'_>> {
    match block_stmts(body).as_slice() {
        [only] => Some(*only),
        _ => None,
    }
}

/// Splits call arguments strictly. A comment or a splat between them gives `None`, because a
/// rewrite that writes the call again would lose it.
fn call_args(call: PyNode<'_>) -> Option<SplitArgs<'_>> {
    let mut positional = Vec::new();
    let mut kwargs = Vec::new();
    for item in call.field(SynField::Arguments)?.named_children() {
        match item.kind() {
            SynKind::ListSplat | SynKind::DictionarySplat | SynKind::Comment => return None,
            SynKind::KeywordArgument => kwargs.push((
                item.field(SynField::Name)?.text(),
                item.field(SynField::Value)?,
            )),
            _ => positional.push(item),
        }
    }
    Some((positional, kwargs))
}

/// Splits a callee into the text of its receiver and its last name.
fn split_callee(callee: PyNode<'_>) -> Option<(Option<&str>, &str)> {
    match callee.kind() {
        SynKind::Attribute => Some((
            Some(callee.field(SynField::Object)?.text()),
            callee.field(SynField::Attribute)?.text(),
        )),
        SynKind::Identifier => Some((None, callee.text())),
        _ => None,
    }
}

/// Whether `node` is the variable `name`, and no attribute or keyword with that name.
fn is_use(node: PyNode<'_>, name: &str) -> bool {
    is_identifier_named(node, name) && !is_label(node)
}

fn count_uses(root: PyNode<'_>, name: &str) -> usize {
    root.dfs().filter(|node| is_use(*node, name)).count()
}

/// The code of `node` with the variable `from` renamed to `to`.
fn substitute_identifier(node: PyNode<'_>, from: &str, to: &str) -> String {
    let edits: Vec<(Range<usize>, String)> = node
        .dfs()
        .filter(|inner| is_use(*inner, from))
        .map(|inner| (inner.range(), to.to_owned()))
        .collect();
    replace_ranges(node.source(), node.range(), &edits)
}

/// The operator between two operands, with the comments around it.
fn text_between<'t>(left: PyNode<'t>, right: PyNode<'t>) -> &'t str {
    left.source()[left.range().end..right.range().start].trim()
}

/// Whether `name` can be the name of a keyword argument.
fn is_valid_py_ident(name: &str) -> bool {
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(is_word)
        && !matches!(
            name,
            "False"
                | "None"
                | "True"
                | "and"
                | "as"
                | "assert"
                | "async"
                | "await"
                | "break"
                | "class"
                | "continue"
                | "def"
                | "del"
                | "elif"
                | "else"
                | "except"
                | "finally"
                | "for"
                | "from"
                | "global"
                | "if"
                | "import"
                | "in"
                | "is"
                | "lambda"
                | "nonlocal"
                | "not"
                | "or"
                | "pass"
                | "raise"
                | "return"
                | "try"
                | "while"
                | "with"
                | "yield"
        )
}

/// The string literal `node` with `.parquet` in place of the first of `exts` that it ends with.
fn replace_literal_ext(node: PyNode<'_>, exts: &[&str]) -> Option<String> {
    let path = python_string_literal(node)?;
    let stem = exts.iter().find_map(|ext| path.strip_suffix(ext))?;
    let quote = node.text().chars().next()?;
    Some(format!("{quote}{stem}.parquet{quote}"))
}

/// Writes arguments that follow another one, each with a comma before it.
fn format_pos_and_kwargs(pos: &[PyNode<'_>], kw: &[(&str, PyNode<'_>)]) -> String {
    pos.iter()
        .map(|value| format!(", {}", value.text()))
        .chain(
            kw.iter()
                .map(|(name, value)| format!(", {name}={}", value.text())),
        )
        .collect()
}

/// The end of the last line of `statement`, which starts its line and shares it with no other code.
fn line_end_of(statement: PyNode<'_>) -> Option<usize> {
    let lines = full_stmt_removal_range(statement)?;
    let text = &statement.source()[lines.clone()];
    Some(lines.start + text.strip_suffix('\n').unwrap_or(text).len())
}

/// Leaves out edits that repeat another one. Two different edits of one range give `None`.
fn dedup_edits(edits: Vec<Edit>) -> Option<Vec<Edit>> {
    let mut unique: BTreeMap<(usize, usize), Edit> = BTreeMap::new();
    for edit in edits {
        let range = range_of(&edit);
        let kept = unique
            .entry((range.start, range.end))
            .or_insert_with(|| edit.clone());
        if text_of(kept) != text_of(&edit) {
            return None;
        }
    }
    validate_edits(unique.into_values().collect())
}

/// The name that the file of `node` binds pandas to, or `pd` when it does not import pandas.
fn pandas_alias(node: PyNode<'_>) -> &str {
    node.root()
        .dfs()
        .filter(|name| name.kind() == SynKind::Identifier && is_bound(*name))
        .find(|name| import_binding(*name).as_deref() == Some("pandas"))
        .map_or("pd", PyNode::text)
}

/// The name that an `import pandas` in the file of `node` binds.
fn imported_pandas(node: PyNode<'_>) -> Option<&str> {
    let imports = node
        .root()
        .dfs()
        .filter(|import| import.kind() == SynKind::ImportStatement);
    for import in imports {
        let mut names = import.field_children(SynField::Name);
        if names.any(|name| name.kind() == SynKind::DottedName && name.text() == "pandas") {
            return Some("pandas");
        }
        let alias = import
            .field_children(SynField::Name)
            .find(|name| field_reads(*name, SynField::Name, "pandas"));
        if let Some(alias) = alias {
            return Some(alias.field(SynField::Alias)?.text());
        }
    }
    None
}

/// Whether `loop_node` holds control flow or a nested function that stops work from moving behind
/// the loop.
fn loop_has_control_escape(loop_node: PyNode<'_>) -> bool {
    loop_node.dfs().any(|node| {
        matches!(
            node.kind(),
            SynKind::ReturnStatement
                | SynKind::Yield
                | SynKind::RaiseStatement
                | SynKind::TryStatement
                | SynKind::FunctionDefinition
                | SynKind::ElseClause
                | SynKind::Await
        )
    })
}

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
pub fn chain_preceding_pandas_output(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let call = call_around(matched)?;
    let parent = call.parent()?;
    let mut edits = Vec::new();
    if parent.kind() == SynKind::ArgumentList {
        let pipe = parent.parent()?;
        if pipe.kind() != SynKind::Call || callee_leaf(pipe) != Some("make_pipeline") {
            return None;
        }
        for prev in call.prev_all() {
            if prev.kind() == SynKind::Call
                && callee_leaf(prev).is_some_and(is_array_producing_step)
            {
                let end = prev.range().end;
                edits.push(insert(end, ".set_output(transform=\"pandas\")"));
            }
        }
    } else if parent.kind() == SynKind::Tuple {
        let list = parent.parent()?;
        let args = list.parent()?;
        let pipe = args.parent()?;
        if list.kind() != SynKind::List
            || args.kind() != SynKind::ArgumentList
            || pipe.kind() != SynKind::Call
            || callee_leaf(pipe) != Some("Pipeline")
        {
            return None;
        }
        for prev_tuple in parent.prev_all() {
            if prev_tuple.kind() != SynKind::Tuple {
                continue;
            }
            let tuple_items = non_comment_children(prev_tuple);
            if let Some(&step) = tuple_items.get(1)
                && step.kind() == SynKind::Call
                && callee_leaf(step).is_some_and(is_array_producing_step)
            {
                let end = step.range().end;
                edits.push(insert(end, ".set_output(transform=\"pandas\")"));
            }
        }
    }
    validate_edits(edits)
}

/// Parses `m["_merge"] == "left_only"|"right_only"` into `(m_name, expected_how, new_how)`.
fn parse_merge_indicator_filter(matched: PyNode<'_>) -> Option<(&str, &'static str, &'static str)> {
    if matched.kind() != SynKind::ComparisonOperator {
        return None;
    }
    if !matched.children().any(|child| child.text() == "==") {
        return None;
    }
    let parts = non_comment_children(matched);
    let &[left_expr, right_expr] = parts.as_slice() else {
        return None;
    };
    let side = python_string_literal(right_expr)?;
    let (expected_how, new_how) = match side.as_str() {
        "left_only" => ("left", "\"left_anti\""),
        "right_only" => ("right", "\"right_anti\""),
        _ => return None,
    };
    if left_expr.kind() != SynKind::Subscript {
        return None;
    }
    let m_inner = left_expr.field(SynField::Value)?;
    if m_inner.kind() != SynKind::Identifier
        || python_string_literal(left_expr.field(SynField::Subscript)?)? != "_merge"
    {
        return None;
    }
    Some((m_inner.text(), expected_how, new_how))
}

/// Rewrites a `pandas` `how="left", indicator=True` merge plus `_merge == "left_only"` filter to `left_anti`.
pub fn pandas_merge_left_anti(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let (m_name, expected_how, new_how) = parse_merge_indicator_filter(matched)?;
    let outer_sub = matched.parent()?;
    if outer_sub.kind() != SynKind::Subscript
        || !outer_sub
            .field(SynField::Value)
            .is_some_and(|val| is_identifier_named(val, m_name))
        || outer_sub.field(SynField::Subscript) != Some(matched)
    {
        return None;
    }
    if outer_sub.parent().is_some_and(|p| {
        p.kind() == SynKind::Attribute && field_reads(p, SynField::Attribute, "drop")
    }) {
        return None;
    }
    let scope = enclosing_scope(outer_sub);
    let use_count = scope
        .dfs()
        .filter(|node| is_identifier_named(*node, m_name) && !is_non_var_identifier(*node))
        .count();
    if use_count != 3 {
        return None;
    }
    let stmt = statement_around(outer_sub)?;
    let (_, assign) = find_binding_in_scope(stmt, m_name)?;
    let merge_call = assign.field(SynField::Right)?;
    if merge_call.kind() != SynKind::Call || callee_leaf(merge_call) != Some("merge") {
        return None;
    }
    let merge = CallEditor::new(merge_call)?;
    if python_string_literal(merge.value("how")?)? != expected_how
        || merge.value("indicator")?.kind() != SynKind::True
    {
        return None;
    }
    validate_edits(vec![
        merge.set_value("how", new_how)?,
        merge.remove_keyword("indicator")?,
        replace(outer_sub.range(), m_name),
    ])
}

fn pick_lambda_param(expr: PyNode<'_>) -> &'static str {
    ["d", "_d", "_df"]
        .into_iter()
        .find(|candidate| count_uses(expr, candidate) == 0)
        .unwrap_or("_frame")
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

fn parse_groupby_agg_chain(node: PyNode<'_>) -> Option<(&str, &str, &str, &str)> {
    if node.kind() != SynKind::Call {
        return None;
    }
    let (pos, kw) = call_args(node)?;
    if !pos.is_empty() || !kw.is_empty() {
        return None;
    }
    let func = attribute_callee(node)?;
    let agg = func.field(SynField::Attribute)?.text();
    if !is_pandas_reduction(agg) {
        return None;
    }
    let sub = field_of_kind(func, SynField::Object, SynKind::Subscript)?;
    let col = sub.field(SynField::Subscript)?.text();
    let gb_call = field_of_kind(sub, SynField::Value, SynKind::Call)?;
    let (Some(df), gb_attr) = split_callee(gb_call.field(SynField::Function)?)? else {
        return None;
    };
    if gb_attr != "groupby" {
        return None;
    }
    let (gb_pos, gb_kw) = call_args(gb_call)?;
    if !gb_kw.is_empty() || gb_pos.len() != 1 {
        return None;
    }
    let key = gb_pos[0].text();
    Some((df, key, col, agg))
}

pub fn pandas_aggregate_merge_back(call: PyNode<'_>) -> Option<Vec<Edit>> {
    if call.kind() != SynKind::Call {
        return None;
    }
    let func = attribute_callee(call)?;
    let method = func.field(SynField::Attribute)?.text();
    let receiver = func.field(SynField::Object)?;
    let (pos, kw) = call_args(call)?;
    if method == "map" {
        if !kw.is_empty() || pos.len() != 1 || receiver.kind() != SynKind::Subscript {
            return None;
        }
        let map_df = receiver.field(SynField::Value)?.text();
        let map_col = receiver.field(SynField::Subscript)?.text();
        let (gb_df, key, col, agg) = parse_groupby_agg_chain(pos[0])?;
        if gb_df != map_df || key != map_col {
            return None;
        }
        return validate_edits(vec![replace(
            call.range(),
            format!("{gb_df}.groupby({key})[{col}].transform(\"{agg}\")"),
        )]);
    }
    if method == "merge" {
        let df_text = receiver.text();
        let right = *pos.first()?;
        let on_node = find_kw(&kw, "on").or_else(|| pos.get(2).copied())?;
        if let Some(how) = find_kw(&kw, "how").or_else(|| pos.get(1).copied())
            && !matches!(python_string_literal(how)?.as_str(), "left" | "inner")
        {
            return None;
        }
        let reset = attribute_callee(right)?;
        if right.kind() != SynKind::Call
            || reset.field(SynField::Attribute)?.text() != "reset_index"
        {
            return None;
        }
        let rename_call = field_of_kind(reset, SynField::Object, SynKind::Call)?;
        let rename_fn = attribute_callee(rename_call)?;
        if rename_fn.field(SynField::Attribute)?.text() != "rename" {
            return None;
        }
        let (r_pos, r_kw) = call_args(rename_call)?;
        if !r_kw.is_empty() || r_pos.len() != 1 {
            return None;
        }
        let new_name = python_string_literal(r_pos[0])?;
        if !is_valid_py_ident(&new_name) {
            return None;
        }
        let (gb_df, key, col, agg) = parse_groupby_agg_chain(rename_fn.field(SynField::Object)?)?;
        if gb_df != df_text || on_node.text() != key {
            return None;
        }
        return validate_edits(vec![replace(
            call.range(),
            format!(
                "{df_text}.assign({new_name}={df_text}.groupby({key})[{col}].transform(\"{agg}\"))"
            ),
        )]);
    }
    None
}

pub fn pandas_assign_echo_keywords(call: PyNode<'_>) -> Option<Vec<Edit>> {
    if call.kind() != SynKind::Call {
        return None;
    }
    let stmt = statement_around(call)?;
    let scope = enclosing_scope(stmt);
    if !accepts_new_names(scope) {
        return None;
    }
    let args = call.field(SynField::Arguments)?;
    let mut echo_kwargs: Vec<(&str, PyNode<'_>)> = Vec::new();
    for arg in args.named_children() {
        if arg.kind() == SynKind::KeywordArgument
            && let Some(k) = field_of_kind(arg, SynField::Name, SynKind::Identifier)
            && let Some(v) = field_of_kind(arg, SynField::Value, SynKind::Identifier)
            && k.text() == v.text()
        {
            echo_kwargs.push((k.text(), v));
        }
    }
    if echo_kwargs.len() < 3 {
        return None;
    }
    let echo_names: BTreeSet<&str> = echo_kwargs.iter().map(|(k, _)| *k).collect();
    let mut bindings: BTreeMap<&str, (PyNode<'_>, PyNode<'_>)> = BTreeMap::new();
    for prev in stmt.prev_all() {
        if prev.kind() == SynKind::Comment {
            continue;
        }
        if prev.kind() != SynKind::ExpressionStatement {
            break;
        }
        let Some(assign) = prev
            .named_children()
            .next()
            .filter(|n| n.kind() == SynKind::Assignment)
        else {
            break;
        };
        let Some(lhs) = field_of_kind(assign, SynField::Left, SynKind::Identifier) else {
            break;
        };
        let Some(rhs) = assign.field(SynField::Right) else {
            break;
        };
        let name = lhs.text();
        if !echo_names.contains(name) || bindings.contains_key(name) {
            break;
        }
        bindings.insert(name, (prev, rhs));
    }
    let mut edits = Vec::new();
    let mut inlined = 0usize;
    for (name, val_node) in &echo_kwargs {
        let Some(&(def_stmt, rhs)) = bindings.get(name) else {
            continue;
        };
        if count_uses(scope, name) != 2 {
            continue;
        }
        edits.push(delete(full_stmt_removal_range(def_stmt)?));
        edits.push(replace(val_node.range(), rhs.text()));
        inlined += 1;
    }
    if echo_kwargs.len().saturating_sub(inlined) >= 3 || inlined == 0 {
        return None;
    }
    validate_edits(edits)
}

pub fn pandas_column_loop(loop_node: PyNode<'_>) -> Option<Vec<Edit>> {
    if let Some(edits) = column_loop_fstring_assign(loop_node) {
        return Some(edits);
    }
    column_loop_reduction(loop_node)
}

fn column_loop_fstring_assign(loop_node: PyNode<'_>) -> Option<Vec<Edit>> {
    if loop_node.kind() != SynKind::ForStatement {
        return None;
    }
    let col_var = field_of_kind(loop_node, SynField::Left, SynKind::Identifier)?.text();
    let iter_text = loop_node.field(SynField::Right)?.text();
    let stmt = single_body_stmt(loop_node.field(SynField::Body)?)?;
    let assign = assignment_of(stmt)?;
    let lhs = field_of_kind(assign, SynField::Left, SynKind::Subscript)?;
    let dst_df = lhs.field(SynField::Value)?.text();
    let dst_key = lhs.field(SynField::Subscript)?;
    let rhs = field_of_kind(assign, SynField::Right, SynKind::Call)?;
    let rhs_fn = attribute_callee(rhs)?;
    let method = rhs_fn.field(SynField::Attribute)?.text();
    let rhs_args_node = rhs.field(SynField::Arguments)?;
    let src_sub = field_of_kind(rhs_fn, SynField::Object, SynKind::Subscript)?;
    let src_df = src_sub.field(SynField::Value)?.text();
    let src_key = src_sub.field(SynField::Subscript)?;
    if count_uses(rhs_args_node, col_var) > 0 {
        return None;
    }
    let rhs_args = rhs_args_node.text();
    let cols_expr = |key: PyNode<'_>| {
        if key.kind() == SynKind::Identifier && key.text() == col_var {
            Some(iter_text.to_owned())
        } else if key.kind() == SynKind::String && count_uses(key, col_var) >= 1 {
            Some(format!("[{} for {col_var} in {iter_text}]", key.text()))
        } else {
            None
        }
    };
    let dst_cols = cols_expr(dst_key)?;
    let src_cols = cols_expr(src_key)?;
    let align_suffix = if dst_cols == src_cols {
        String::new()
    } else if src_cols == iter_text
        && let Some(suffix) = extract_fstring_suffix(dst_key, col_var)
    {
        format!(".add_suffix(\"{suffix}\")")
    } else {
        format!(".set_axis({dst_cols}, axis=1)")
    };
    validate_edits(vec![replace(
        loop_node.range(),
        format!("{dst_df}[{dst_cols}] = {src_df}[{src_cols}].{method}{rhs_args}{align_suffix}"),
    )])
}

fn extract_fstring_suffix(node: PyNode<'_>, var: &str) -> Option<String> {
    if node.kind() != SynKind::String {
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

fn column_loop_reduction(loop_node: PyNode<'_>) -> Option<Vec<Edit>> {
    let clause = if loop_node.kind() == SynKind::ForStatement {
        loop_node
    } else {
        loop_node
            .named_children()
            .find(|n| n.kind() == SynKind::ForInClause)?
    };
    if matches!(
        clause.field(SynField::Right)?.kind(),
        SynKind::Tuple | SynKind::String | SynKind::Set
    ) {
        return None;
    }
    let (col_var, iter_text) = match loop_node.kind() {
        SynKind::ForStatement => (
            field_of_kind(loop_node, SynField::Left, SynKind::Identifier)?.text(),
            loop_node.field(SynField::Right)?.text(),
        ),
        SynKind::ListComprehension | SynKind::DictionaryComprehension => {
            let mut clauses = loop_node
                .named_children()
                .filter(|n| matches!(n.kind(), SynKind::ForInClause | SynKind::IfClause));
            let clause = clauses.next()?;
            if clause.kind() != SynKind::ForInClause || clauses.next().is_some() {
                return None;
            }
            (
                field_of_kind(clause, SynField::Left, SynKind::Identifier)?.text(),
                clause.field(SynField::Right)?.text(),
            )
        }
        _ => return None,
    };
    if loop_node.kind() == SynKind::ListComprehension {
        let vec_expr = vectorize_column_expr(loop_node.field(SynField::Body)?, col_var, iter_text)?;
        return validate_edits(vec![replace(
            loop_node.range(),
            format!("{vec_expr}.tolist()"),
        )]);
    }
    if loop_node.kind() == SynKind::DictionaryComprehension {
        let body = field_of_kind(loop_node, SynField::Body, SynKind::Pair)?;
        if body.field(SynField::Key)?.text() != col_var {
            return None;
        }
        let vec_expr = vectorize_column_expr(body.field(SynField::Value)?, col_var, iter_text)?;
        return validate_edits(vec![replace(
            loop_node.range(),
            format!("{vec_expr}.to_dict()"),
        )]);
    }
    column_loop_reduction_for(loop_node, col_var, iter_text)
}

fn column_loop_reduction_for(
    loop_node: PyNode<'_>,
    col_var: &str,
    iter_text: &str,
) -> Option<Vec<Edit>> {
    let stmt = single_body_stmt(loop_node.field(SynField::Body)?)?;
    if stmt.kind() != SynKind::ExpressionStatement {
        return None;
    }
    let expr = stmt.named_children().next()?;
    if expr.kind() == SynKind::Call
        && let Some((Some(out), attr)) = expr.field(SynField::Function).and_then(split_callee)
        && attr == "append"
    {
        let (pos, kw) = call_args(expr)?;
        if !kw.is_empty() || pos.len() != 1 {
            return None;
        }
        let arg = pos[0];
        if arg.kind() == SynKind::Tuple {
            let items: Vec<PyNode<'_>> = arg.named_children().collect();
            if items.len() == 2 && items[0].text() == col_var {
                let vec_expr = vectorize_column_expr(items[1], col_var, iter_text)?;
                return validate_edits(vec![replace(
                    loop_node.range(),
                    format!("{out}.extend({vec_expr}.items())"),
                )]);
            }
        }
        let vec_expr = vectorize_column_expr(arg, col_var, iter_text)?;
        return validate_edits(vec![replace(
            loop_node.range(),
            format!("{out}.extend({vec_expr}.tolist())"),
        )]);
    }
    if expr.kind() == SynKind::Assignment {
        let lhs = field_of_kind(expr, SynField::Left, SynKind::Subscript)?;
        if lhs.field(SynField::Subscript)?.text() != col_var {
            return None;
        }
        let out = lhs.field(SynField::Value)?.text();
        let vec_expr = vectorize_column_expr(expr.field(SynField::Right)?, col_var, iter_text)?;
        return validate_edits(vec![replace(
            loop_node.range(),
            format!("{out}.update({vec_expr}.to_dict())"),
        )]);
    }
    None
}

fn vectorize_column_expr(node: PyNode<'_>, col_var: &str, iter_text: &str) -> Option<String> {
    match node.kind() {
        SynKind::ParenthesizedExpression => {
            let inner = node.named_children().next()?;
            vectorize_column_expr(inner, col_var, iter_text)
        }
        SynKind::Subscript => {
            let sub = node.field(SynField::Subscript)?;
            if sub.kind() == SynKind::Identifier && sub.text() == col_var {
                let frame = node.field(SynField::Value)?.text();
                return Some(format!("{frame}[{iter_text}]"));
            }
            None
        }
        SynKind::Call => {
            let func = attribute_callee(node)?;
            let method = func.field(SynField::Attribute)?.text();
            let obj = func.field(SynField::Object)?;
            let args = node.field(SynField::Arguments)?;
            if count_uses(args, col_var) > 0 {
                return None;
            }
            let inner = vectorize_column_expr(obj, col_var, iter_text)?;
            Some(format!("{inner}.{method}{}", args.text()))
        }
        SynKind::BinaryOperator => {
            let left = node.field(SynField::Left)?;
            let right = node.field(SynField::Right)?;
            let op = text_between(left, right);
            let method = match op {
                "+" => "add",
                "-" => "sub",
                "*" => "mul",
                "/" => "div",
                _ => return None,
            };
            if count_uses(right, col_var) > 0 {
                return None;
            }
            let lhs_vec = vectorize_column_expr(left, col_var, iter_text)?;
            Some(format!("{lhs_vec}.{method}({}, axis=0)", right.text()))
        }
        _ => None,
    }
}

pub fn pandas_column_loop_to_long(node: PyNode<'_>) -> Option<Vec<Edit>> {
    if node.kind() == SynKind::ListComprehension {
        return column_loop_to_long_comp(node);
    }
    if node.kind() == SynKind::ForStatement {
        return column_loop_to_long_for(node);
    }
    None
}

fn extract_melt_spec(expr: PyNode<'_>, col_var: &str, value_vars: &str) -> Option<String> {
    let mut var_name = None;
    let mut value_name = None;
    let mut df_text = None;
    let mut id_vars: Vec<&str> = Vec::new();
    for node in expr.dfs() {
        if node.kind() == SynKind::Call
            && let Some(func) = attribute_callee(node)
        {
            let attr = func.field(SynField::Attribute)?.text();
            let (_, kw) = call_args(node)?;
            if attr == "assign" {
                for (k, v) in &kw {
                    if v.text() == col_var {
                        var_name = Some(*k);
                    }
                }
            } else if attr == "rename"
                && let Some(cols_dict) =
                    find_kw(&kw, "columns").filter(|d| d.kind() == SynKind::Dictionary)
            {
                for pair in cols_dict
                    .named_children()
                    .filter(|p| p.kind() == SynKind::Pair)
                {
                    if field_reads(pair, SynField::Key, col_var)
                        && let Some(v) = pair.field(SynField::Value).and_then(python_string_literal)
                    {
                        value_name = Some(v);
                    }
                }
            }
        }
        if node.kind() == SynKind::Subscript
            && let Some(sub) = field_of_kind(node, SynField::Subscript, SynKind::List)
        {
            let items: Vec<PyNode<'_>> = sub.named_children().collect();
            if items.iter().any(|it| it.text() == col_var) {
                df_text = Some(node.field(SynField::Value)?.text());
                id_vars = items
                    .iter()
                    .filter(|it| it.text() != col_var)
                    .map(|it| it.text())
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

/// The first argument of `pd.concat(...)`.
fn concat_operand(call: PyNode<'_>) -> Option<PyNode<'_>> {
    let callee = field_of_kind(call, SynField::Function, SynKind::Attribute)?;
    if call.kind() != SynKind::Call || !matches!(callee.text(), "pd.concat" | "pandas.concat") {
        return None;
    }
    call_args(call)?.0.first().copied()
}

/// The first `pd.concat(name)` in `statement`.
fn find_concat_of<'t>(statement: PyNode<'t>, name: &str) -> Option<PyNode<'t>> {
    statement
        .dfs()
        .find(|node| concat_operand(*node).is_some_and(|operand| operand.text() == name))
}

fn column_loop_to_long_comp(comp: PyNode<'_>) -> Option<Vec<Edit>> {
    let mut clauses = comp
        .named_children()
        .filter(|n| matches!(n.kind(), SynKind::ForInClause | SynKind::IfClause));
    let clause = clauses.next()?;
    if clause.kind() != SynKind::ForInClause || clauses.next().is_some() {
        return None;
    }
    let col_var = field_of_kind(clause, SynField::Left, SynKind::Identifier)?.text();
    let value_vars = clause.field(SynField::Right)?.text();
    let melt = extract_melt_spec(comp.field(SynField::Body)?, col_var, value_vars)?;
    if let Some(args) = comp.parent().filter(|p| p.kind() == SynKind::ArgumentList)
        && let Some(concat_call) = args
            .parent()
            .filter(|call| concat_operand(*call) == Some(comp))
    {
        return validate_edits(vec![replace(concat_call.range(), melt)]);
    }
    let assign = comp.parent().filter(|p| p.kind() == SynKind::Assignment)?;
    let parts_var = field_of_kind(assign, SynField::Left, SynKind::Identifier)?.text();
    let def_stmt = assign
        .parent()
        .filter(|p| p.kind() == SynKind::ExpressionStatement)?;
    let scope = enclosing_scope(def_stmt);
    if count_uses(scope, parts_var) != 2 {
        return None;
    }
    let next_stmt = def_stmt.next()?;
    let concat_call = find_concat_of(next_stmt, parts_var)?;
    validate_edits(vec![
        delete(full_stmt_removal_range(def_stmt)?),
        replace(concat_call.range(), melt),
    ])
}

fn column_loop_to_long_for(loop_node: PyNode<'_>) -> Option<Vec<Edit>> {
    let col_var = field_of_kind(loop_node, SynField::Left, SynKind::Identifier)?.text();
    let value_vars = loop_node.field(SynField::Right)?.text();
    let prev_stmt = loop_node.prev()?;
    let init = assignment_of(prev_stmt)?;
    let parts_var = field_of_kind(init, SynField::Left, SynKind::Identifier)?.text();
    if init.field(SynField::Right)?.text() != "[]" {
        return None;
    }
    let next_stmt = loop_node.next()?;
    let scope = enclosing_scope(loop_node);
    if count_uses(scope, parts_var) != 3 {
        return None;
    }
    let concat_call = find_concat_of(next_stmt, parts_var)?;
    let body = loop_node.field(SynField::Body)?;
    let statements = non_comment_children(body);
    if statements.len() > 2
        || statements
            .iter()
            .any(|stmt| stmt.kind() != SynKind::ExpressionStatement)
        || statements.len() == 2
            && statements[0]
                .named_children()
                .next()?
                .field(SynField::Left)?
                .kind()
                != SynKind::Identifier
    {
        return None;
    }
    let melt = extract_melt_spec(loop_node.field(SynField::Body)?, col_var, value_vars)?;
    validate_edits(vec![
        delete(full_stmt_removal_range(prev_stmt)?),
        delete(full_stmt_removal_range(loop_node)?),
        replace(concat_call.range(), melt),
    ])
}

fn loop_escapes_before_post_concat(loop_node: PyNode<'_>) -> bool {
    loop_node.dfs().any(|n| {
        matches!(
            n.kind(),
            SynKind::ReturnStatement
                | SynKind::Yield
                | SynKind::RaiseStatement
                | SynKind::FunctionDefinition
                | SynKind::Await
        ) || (n.kind() == SynKind::ElseClause && n.parent() == Some(loop_node))
    })
}

pub fn pandas_concat_in_loop(assign: PyNode<'_>) -> Option<Vec<Edit>> {
    if assign.kind() != SynKind::Assignment {
        return None;
    }
    let out_text = assign.field(SynField::Left)?.text();
    let rhs = assign.field(SynField::Right)?;
    let (concat_call, chain_suffix) = if rhs.kind() == SynKind::Call
        && rhs
            .field(SynField::Function)
            .is_some_and(|f| matches!(f.text(), "pd.concat" | "pandas.concat" | "concat"))
    {
        (rhs, "")
    } else if rhs.kind() == SynKind::Call
        && let Some(fn_attr) = attribute_callee(rhs)
        && let Some(inner) = field_of_kind(fn_attr, SynField::Object, SynKind::Call)
        && inner
            .field(SynField::Function)
            .is_some_and(|f| matches!(f.text(), "pd.concat" | "pandas.concat" | "concat"))
    {
        let suffix = &rhs.source()[inner.range().end..rhs.range().end];
        (inner, suffix)
    } else {
        return None;
    };
    let concat_fn = concat_call.field(SynField::Function)?.text();
    let (pos, kw) = call_args(concat_call)?;
    let seq = pos
        .first()
        .copied()
        .filter(|n| matches!(n.kind(), SynKind::List | SynKind::Tuple))?;
    let items: Vec<PyNode<'_>> = seq.named_children().collect();
    if items.len() != 2 || items[0].text() != out_text || items[1].kind() == SynKind::ListSplat {
        return None;
    }
    let piece = items[1].text();
    let stmt = assign
        .parent()
        .filter(|p| p.kind() == SynKind::ExpressionStatement)?;
    let loop_node = stmt
        .ancestors()
        .find(|a| matches!(a.kind(), SynKind::ForStatement | SynKind::WhileStatement))?;
    if loop_escapes_before_post_concat(loop_node) || count_uses(loop_node, out_text) != 2 {
        return None;
    }
    let indent = indent_of(loop_node)?;
    let after_loop = line_end_of(loop_node)?;
    let frames = fresh_name(assign, "frames");
    let extra = format_pos_and_kwargs(&pos[1..], &kw);
    validate_edits(vec![
        insert(
            loop_node.range().start,
            format!("{frames} = [{out_text}]\n{indent}"),
        ),
        replace(assign.range(), format!("{frames}.append({piece})")),
        insert(
            after_loop,
            format!("\n{indent}{out_text} = {concat_fn}({frames}{extra}){chain_suffix}"),
        ),
    ])
}

pub fn pandas_csv_round_trip(write_call: PyNode<'_>) -> Option<Vec<Edit>> {
    if write_call.kind() != SynKind::Call {
        return None;
    }
    let write_fn = attribute_callee(write_call)?;
    let write_attr = write_fn.field(SynField::Attribute)?;
    if write_attr.text() != "to_csv" {
        return None;
    }
    let (w_pos, w_kw) = call_args(write_call)?;
    let path_node = *w_pos.first()?;
    if w_pos.len() != 1 || w_kw.iter().any(|(k, _)| *k != "index") {
        return None;
    }
    let path_text = path_node.text();
    let scope = if path_node.kind() == SynKind::String {
        write_call.root()
    } else {
        let stmt = statement_around(write_call)?;
        let (_, binding) = find_binding_in_scope(stmt, path_text)?;
        if !binding
            .field(SynField::Right)?
            .dfs()
            .any(|n| replace_literal_ext(n, &[".csv"]).is_some())
        {
            return None;
        }
        enclosing_scope(write_call)
    };
    if !accepts_new_names(scope) {
        return None;
    }
    let mut edits = vec![replace(write_attr.range(), "to_parquet")];
    let mut found_read = false;
    for node in scope.dfs() {
        if node.kind() == SynKind::Call
            && let Some(func) = attribute_callee(node)
            && let Some(attr) = func.field(SynField::Attribute)
            && attr.text() == "read_csv"
            && let Some((r_pos, r_kw)) = call_args(node)
            && r_pos.len() == 1
            && r_pos[0].text() == path_text
        {
            if !r_kw.is_empty() {
                return None;
            }
            found_read = true;
            edits.push(replace(attr.range(), "read_parquet"));
        }
    }
    if !found_read {
        return None;
    }
    rename_scope_path_ext(scope, path_node, &[".csv"], &mut edits);
    dedup_edits(edits)
}

fn rename_scope_path_ext(
    scope: PyNode<'_>,
    path_node: PyNode<'_>,
    exts: &[&str],
    edits: &mut Vec<Edit>,
) {
    if let Some(renamed) = replace_literal_ext(path_node, exts) {
        let orig = path_node.text();
        for lit in scope.dfs() {
            if lit.kind() == SynKind::String && lit.text() == orig {
                edits.push(replace(lit.range(), renamed.as_str()));
            }
        }
        return;
    }
    if path_node.kind() == SynKind::Identifier {
        let var = path_node.text();
        for node in scope.dfs() {
            if node.kind() == SynKind::Assignment
                && field_reads(node, SynField::Left, var)
                && let Some(rhs) = node.field(SynField::Right)
            {
                for lit in rhs.dfs() {
                    if let Some(renamed) = replace_literal_ext(lit, exts) {
                        edits.push(replace(lit.range(), renamed));
                    }
                }
            }
        }
        return;
    }
    for lit in path_node.dfs() {
        if let Some(renamed) = replace_literal_ext(lit, exts) {
            let orig = lit.text();
            for other in scope.dfs() {
                if other.kind() == SynKind::String && other.text() == orig {
                    edits.push(replace(other.range(), renamed.as_str()));
                }
            }
        }
    }
}

pub fn pandas_filter_before_frame(comp: PyNode<'_>) -> Option<Vec<Edit>> {
    if comp.kind() != SynKind::ListComprehension {
        return None;
    }
    let args_node = comp
        .parent()
        .filter(|p| p.kind() == SynKind::ArgumentList)?;
    let df_call = args_node.parent().filter(|p| p.kind() == SynKind::Call)?;
    let (pos, kw) = call_args(df_call)?;
    if pos.len() != 1 || pos[0] != comp {
        return None;
    }
    let mut clauses = comp
        .named_children()
        .filter(|n| matches!(n.kind(), SynKind::ForInClause | SynKind::IfClause));
    let for_clause = clauses
        .next()
        .filter(|c| c.kind() == SynKind::ForInClause)?;
    let if_clause = clauses.next().filter(|c| c.kind() == SynKind::IfClause)?;
    if clauses.next().is_some() {
        return None;
    }
    let row_var = field_of_kind(for_clause, SynField::Left, SynKind::Identifier)?.text();
    let iter_text = for_clause.field(SynField::Right)?.text();
    let body = comp.field(SynField::Body)?;
    let slice_suffix = if body.kind() == SynKind::Identifier && body.text() == row_var {
        String::new()
    } else if body.kind() == SynKind::Subscript
        && field_reads(body, SynField::Value, row_var)
        && let Some(sub) = field_of_kind(body, SynField::Subscript, SynKind::Slice)
    {
        format!(".iloc[:, {}]", sub.text())
    } else {
        return None;
    };
    let cond = if_clause.named_children().next()?;
    if (find_kw(&kw, "columns").is_some()
        && cond.dfs().any(|n| {
            n.kind() == SynKind::Subscript
                && n.field(SynField::Subscript)
                    .is_some_and(|s| s.kind() == SynKind::Integer)
        }))
        || cond.dfs().any(|n| {
            n.kind() == SynKind::ComparisonOperator
                && n.children()
                    .any(|c| matches!(c.kind(), SynKind::TokenIn | SynKind::TokenNotIn))
                && n.named_children()
                    .last()
                    .is_some_and(|right| count_uses(right, row_var) > 0)
        })
    {
        return None;
    }
    let cond_d = translate_row_filter_cond(cond, row_var, "d")?;
    let fn_text = df_call.field(SynField::Function)?.text();
    let kw_suffix = format_pos_and_kwargs(&[], &kw);
    validate_edits(vec![replace(
        df_call.range(),
        format!(
            "{fn_text}({iter_text}{kw_suffix}).loc[lambda d: {cond_d}]{slice_suffix}.reset_index(drop=True)"
        ),
    )])
}

fn translate_boolean_expr(
    node: PyNode<'_>,
    recurse: &dyn Fn(PyNode<'_>) -> Option<String>,
    operand: &dyn Fn(PyNode<'_>) -> Option<String>,
) -> Option<String> {
    match node.kind() {
        SynKind::ParenthesizedExpression => {
            let inner = node.named_children().next()?;
            Some(format!("({})", recurse(inner)?))
        }
        SynKind::BooleanOperator => {
            let left = node.field(SynField::Left)?;
            let right = node.field(SynField::Right)?;
            let op = text_between(left, right);
            let bit_op = match op {
                "and" => "&",
                "or" => "|",
                _ => return None,
            };
            let l = recurse(left)?;
            let r = recurse(right)?;
            Some(format!("({l}) {bit_op} ({r})"))
        }
        SynKind::NotOperator => {
            let arg = node.field(SynField::Argument)?;
            Some(format!("~({})", recurse(arg)?))
        }
        SynKind::ComparisonOperator => {
            let parts: Vec<PyNode<'_>> = node.named_children().collect();
            if parts.len() != 2 {
                return None;
            }
            let op = text_between(parts[0], parts[1]);
            let l = operand(parts[0])?;
            let r = operand(parts[1])?;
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

fn translate_row_filter_cond(node: PyNode<'_>, row_var: &str, df_var: &str) -> Option<String> {
    translate_boolean_expr(
        node,
        &|n| translate_row_filter_cond(n, row_var, df_var),
        &|n| translate_row_filter_atom(n, row_var, df_var),
    )
}

fn translate_row_filter_atom(node: PyNode<'_>, row_var: &str, df_var: &str) -> Option<String> {
    if node.kind() == SynKind::Subscript && field_reads(node, SynField::Value, row_var) {
        let sub = node.field(SynField::Subscript)?;
        if sub.kind() == SynKind::Integer || python_string_literal(sub).is_some() {
            return Some(format!("{df_var}[{}]", sub.text()));
        }
        return None;
    }
    if count_uses(node, row_var) > 0 {
        return None;
    }
    Some(node.text().to_owned())
}

fn extract_filter_step<'t>(stmt: PyNode<'t>, df_name: &str) -> Option<PyNode<'t>> {
    let assign = assignment_of(stmt)?;
    if assign.field(SynField::Left)?.text() != df_name {
        return None;
    }
    let rhs = field_of_kind(assign, SynField::Right, SynKind::Subscript)?;
    let val = rhs.field(SynField::Value)?;
    let is_df_direct = val.kind() == SynKind::Identifier && val.text() == df_name;
    let is_df_loc = val.kind() == SynKind::Attribute
        && field_reads(val, SynField::Object, df_name)
        && field_reads(val, SynField::Attribute, "loc");
    if !is_df_direct && !is_df_loc {
        return None;
    }
    let mut subs = rhs.field_children(SynField::Subscript);
    let only = subs.next()?;
    subs.next().is_none().then_some(only)
}

fn rewrite_df_ladder(
    first: PyNode<'_>,
    render_step: impl Fn(PyNode<'_>, &str) -> Option<String>,
) -> Option<Vec<Edit>> {
    let assign = assignment_of(first)?;
    let df_name = field_of_kind(assign, SynField::Left, SynKind::Identifier)?.text();
    let source = first.source();
    let indent = indent_of(first)?;
    let mut steps = vec![render_step(first, df_name)?];
    let mut last_end = first.range().end;
    for next in first.next_all() {
        if next.kind() == SynKind::Comment {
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
        let Some(step) = render_step(next, df_name) else {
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
    validate_edits(vec![replace(
        first.range().start..last_end,
        lines.join("\n"),
    )])
}

pub fn pandas_filter_ladder(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    rewrite_df_ladder(matched, |stmt, df_name| {
        let cond = extract_filter_step(stmt, df_name)?;
        if cond.kind() == SynKind::Lambda {
            Some(format!(".loc[{}]", cond.text()))
        } else {
            let param = pick_lambda_param(cond);
            let rewritten = substitute_identifier(cond, df_name, param);
            Some(format!(".loc[lambda {param}: {rewritten}]"))
        }
    })
}

fn extract_col_write_step<'t>(stmt: PyNode<'t>, df_name: &str) -> Option<(String, PyNode<'t>)> {
    let assign = assignment_of(stmt)?;
    let lhs = field_of_kind(assign, SynField::Left, SynKind::Subscript)?;
    if lhs.field(SynField::Value)?.text() != df_name {
        return None;
    }
    let key = python_string_literal(lhs.field(SynField::Subscript)?)?;
    if !is_valid_py_ident(&key) {
        return None;
    }
    Some((key, assign.field(SynField::Right)?))
}

pub fn pandas_frame_column_write(first: PyNode<'_>) -> Option<Vec<Edit>> {
    let assign = assignment_of(first)?;
    let lhs = field_of_kind(assign, SynField::Left, SynKind::Subscript)?;
    let df_name = field_of_kind(lhs, SynField::Value, SynKind::Identifier)?.text();
    let indent = indent_of(first)?;
    let mut steps = vec![extract_col_write_step(first, df_name)?];
    let mut comments = BTreeMap::new();
    let mut last_node = first;
    for next in first.next_all() {
        if next.kind() == SynKind::Comment {
            if first.source()[last_node.range().end..next.range().start].contains('\n') {
                return None;
            }
            comments.insert(steps.len() - 1, next.text());
            last_node = next;
            continue;
        }
        let Some(step) = extract_col_write_step(next, df_name) else {
            break;
        };
        steps.push(step);
        last_node = next;
    }
    let mut seen = BTreeSet::new();
    let mut entries = Vec::new();
    for (col, rhs) in &steps {
        if !seen.insert(col.as_str()) {
            return None;
        }
        if seen.len() > 1
            && rhs.dfs().any(|n| {
                (n.kind() == SynKind::Subscript
                    && field_reads(n, SynField::Value, df_name)
                    && n.field(SynField::Subscript)
                        .and_then(python_string_literal)
                        .is_none())
                    || (n.kind() == SynKind::Attribute
                        && field_reads(n, SynField::Object, df_name)
                        && n.field(SynField::Attribute)
                            .is_some_and(|attr| seen.contains(attr.text())))
            })
        {
            return None;
        }
        let reads_earlier = rhs.dfs().any(|n| {
            n.kind() == SynKind::Subscript
                && field_reads(n, SynField::Value, df_name)
                && n.field(SynField::Subscript)
                    .and_then(python_string_literal)
                    .is_some_and(|k| seen.contains(k.as_str()) && k != *col)
        });
        let val_expr = if reads_earlier {
            let pandas = imported_pandas(first)?;
            let mut columns = Vec::new();
            for usage in rhs.dfs().filter(|n| is_use(*n, df_name)) {
                let sub = usage.parent().filter(|n| n.kind() == SynKind::Subscript)?;
                let key = sub.field(SynField::Subscript)?;
                python_string_literal(key)?;
                columns.push((sub.range(), format!("{pandas}.col({})", key.text())));
            }
            replace_ranges(first.source(), rhs.range(), &columns)
        } else {
            rhs.text().to_owned()
        };
        entries.push(format!("{col}={val_expr}"));
    }
    let mut end_offset = last_node.range().end;
    let is_return = last_node.next().is_some_and(|next| {
        if next.kind() == SynKind::ReturnStatement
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
    validate_edits(vec![replace(first.range().start..end_offset, text)])
}

pub fn pandas_frame_growth_in_loop(assign: PyNode<'_>) -> Option<Vec<Edit>> {
    if assign.kind() != SynKind::Assignment {
        return None;
    }
    let lhs = field_of_kind(assign, SynField::Left, SynKind::Subscript)?;
    let loc_attr = field_of_kind(lhs, SynField::Value, SynKind::Attribute)?;
    if loc_attr.field(SynField::Attribute)?.text() != "loc" {
        return None;
    }
    let df_name = loc_attr.field(SynField::Object)?.text();
    let row_expr = assign
        .field(SynField::Right)
        .filter(|row| row.kind() != SynKind::ExpressionList)?
        .text();
    let stmt = assign
        .parent()
        .filter(|p| p.kind() == SynKind::ExpressionStatement)?;
    let loop_node = stmt
        .ancestors()
        .find(|a| matches!(a.kind(), SynKind::ForStatement | SynKind::WhileStatement))?;
    if loop_has_control_escape(loop_node) || count_uses(loop_node, df_name) != 2 {
        return None;
    }
    let indent = indent_of(loop_node)?;
    let after_loop = line_end_of(loop_node)?;
    let rows_var = fresh_name(assign, "rows");
    let pd_alias = pandas_alias(assign);
    if let Some(prev) = loop_node.prev()
        && prev.kind() == SynKind::ExpressionStatement
        && let Some(init) = prev
            .named_children()
            .next()
            .filter(|n| n.kind() == SynKind::Assignment)
        && field_reads(init, SynField::Left, df_name)
        && let Some(rhs) = field_of_kind(init, SynField::Right, SynKind::Call)
        && rhs
            .field(SynField::Function)
            .is_some_and(|f| matches!(f.text(), "pd.DataFrame" | "pandas.DataFrame"))
        && let Some((pos, kw)) = call_args(rhs)
        && pos.is_empty()
    {
        let df_fn = rhs.field(SynField::Function)?.text();
        let kw_suffix = format_pos_and_kwargs(&[], &kw);
        return validate_edits(vec![
            replace(prev.range(), format!("{rows_var} = []")),
            replace(assign.range(), format!("{rows_var}.append({row_expr})")),
            insert(
                after_loop,
                format!("\n{indent}{df_name} = {df_fn}({rows_var}{kw_suffix})"),
            ),
        ]);
    }
    validate_edits(vec![
        insert(
            loop_node.range().start,
            format!("{rows_var} = []\n{indent}"),
        ),
        replace(assign.range(), format!("{rows_var}.append({row_expr})")),
        insert(
            after_loop,
            format!(
                "\n{indent}{df_name} = {pd_alias}.concat([{df_name}, {pd_alias}.DataFrame({rows_var}, columns={df_name}.columns)], ignore_index=True)"
            ),
        ),
    ])
}

pub fn pandas_frame_rebuilt_from_columns(call: PyNode<'_>) -> Option<Vec<Edit>> {
    if call.kind() != SynKind::Call {
        return None;
    }
    let (pos, kw) = call_args(call)?;
    if !kw.is_empty() || pos.len() != 1 || pos[0].kind() != SynKind::Dictionary {
        return None;
    }
    let mut raw_name: Option<&str> = None;
    let mut src_cols = Vec::new();
    let mut renames = Vec::new();
    let mut seen_src = BTreeSet::new();
    for pair in pos[0].named_children() {
        if pair.kind() != SynKind::Pair {
            return None;
        }
        let key_node = pair.field(SynField::Key)?;
        let new_col = python_string_literal(key_node)?;
        let val = field_of_kind(pair, SynField::Value, SynKind::Subscript)?;
        let raw = val.field(SynField::Value)?.text();
        if *raw_name.get_or_insert(raw) != raw {
            return None;
        }
        let sub_node = val.field(SynField::Subscript)?;
        let old_col = python_string_literal(sub_node)?;
        src_cols.push(sub_node.text());
        if old_col != new_col {
            renames.push(format!("{}: {}", sub_node.text(), key_node.text()));
        }
        if !seen_src.insert(old_col) {
            return None;
        }
    }
    let raw = raw_name?;
    let stmt = statement_around(call)?;
    let frame = if let Some((_, binding)) = find_binding_in_scope(stmt, raw) {
        let rhs = binding.field(SynField::Right)?;
        rhs.kind() == SynKind::Call
            && matches!(
                rhs.field(SynField::Function)?.text(),
                "pd.DataFrame" | "pandas.DataFrame" | "pd.read_csv" | "pd.read_parquet"
            )
    } else {
        let function = call
            .ancestors()
            .find(|n| n.kind() == SynKind::FunctionDefinition)?;
        function
            .field(SynField::Parameters)?
            .named_children()
            .any(|param| {
                param.kind() == SynKind::TypedParameter
                    && param
                        .named_children()
                        .next()
                        .is_some_and(|n| n.text() == raw)
                    && param.field(SynField::Type).is_some_and(|ty| {
                        matches!(ty.text(), "pd.DataFrame" | "pandas.DataFrame" | "DataFrame")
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
    validate_edits(vec![replace(call.range(), text)])
}

pub fn pandas_groupby_loop_collects(loop_node: PyNode<'_>) -> Option<Vec<Edit>> {
    if loop_node.kind() != SynKind::ForStatement {
        return None;
    }
    let header = extract_groupby_loop_header(loop_node)?;
    let prev_stmt = loop_node.prev()?;
    let init = assignment_of(prev_stmt)?;
    let rows_var = field_of_kind(init, SynField::Left, SynKind::Identifier)?.text();
    if init.field(SynField::Right)?.text() != "[]" {
        return None;
    }
    let body_stmt = single_body_stmt(loop_node.field(SynField::Body)?)?;
    let app_call = body_stmt.named_children().next().filter(|n| {
        body_stmt.kind() == SynKind::ExpressionStatement && n.kind() == SynKind::Call
    })?;
    let (Some(app_obj), app_attr) = split_callee(app_call.field(SynField::Function)?)? else {
        return None;
    };
    if app_obj != rows_var || app_attr != "append" {
        return None;
    }
    let (app_pos, app_kw) = call_args(app_call)?;
    if !app_kw.is_empty() || app_pos.len() != 1 {
        return None;
    }
    let next_stmt = loop_node.next()?;
    let scope = enclosing_scope(loop_node);
    if count_uses(scope, rows_var) != 3 {
        return None;
    }
    let df_call = next_stmt.dfs().find(|n| {
        n.kind() == SynKind::Call
            && n.field(SynField::Function)
                .is_some_and(|f| matches!(f.text(), "pd.DataFrame" | "pandas.DataFrame"))
            && call_args(*n).is_some_and(|(p, _)| p.first().is_some_and(|a| a.text() == rows_var))
    })?;
    let pairs = extract_groupby_agg_pairs(app_pos[0], df_call)?;
    let agg_expr = build_named_agg_expr(&header, &pairs)?;
    validate_edits(vec![
        delete(full_stmt_removal_range(prev_stmt)?),
        delete(full_stmt_removal_range(loop_node)?),
        replace(df_call.range(), agg_expr),
    ])
}

/// The parts of `for key, part in df.groupby("column"):`.
struct GroupbyLoop<'t> {
    df_text: &'t str,
    /// The grouping column as it is written, with its quotes.
    column_expr: &'t str,
    column: String,
    key_var: &'t str,
    part_var: &'t str,
}

fn extract_groupby_loop_header(loop_node: PyNode<'_>) -> Option<GroupbyLoop<'_>> {
    let vars: Vec<PyNode<'_>> = loop_node.field(SynField::Left)?.named_children().collect();
    if vars.len() != 2
        || vars[0].kind() != SynKind::Identifier
        || vars[1].kind() != SynKind::Identifier
    {
        return None;
    }
    let gb_call = field_of_kind(loop_node, SynField::Right, SynKind::Call)?;
    let (Some(df_text), gb_attr) = split_callee(gb_call.field(SynField::Function)?)? else {
        return None;
    };
    if gb_attr != "groupby" {
        return None;
    }
    let (gb_pos, gb_kw) = call_args(gb_call)?;
    if gb_pos.len() != 1 || !gb_kw.is_empty() {
        return None;
    }
    Some(GroupbyLoop {
        df_text,
        column_expr: gb_pos[0].text(),
        column: python_string_literal(gb_pos[0])?,
        key_var: vars[0].text(),
        part_var: vars[1].text(),
    })
}

fn extract_groupby_agg_pairs<'t>(
    record: PyNode<'t>,
    df_call: PyNode<'t>,
) -> Option<Vec<(String, PyNode<'t>)>> {
    if record.kind() == SynKind::Dictionary {
        let mut pairs = Vec::new();
        for p in record.named_children() {
            if p.kind() != SynKind::Pair {
                return None;
            }
            pairs.push((
                python_string_literal(p.field(SynField::Key)?)?,
                p.field(SynField::Value)?,
            ));
        }
        return Some(pairs);
    }
    if !matches!(record.kind(), SynKind::Tuple | SynKind::List) {
        return None;
    }
    let (_, df_kw) = call_args(df_call)?;
    let cols_node = find_kw(&df_kw, "columns")
        .filter(|c| matches!(c.kind(), SynKind::List | SynKind::Tuple))?;
    let col_names: Option<Vec<String>> = cols_node
        .named_children()
        .map(python_string_literal)
        .collect();
    let col_names = col_names?;
    let vals: Vec<PyNode<'t>> = record.named_children().collect();
    if col_names.len() != vals.len() {
        return None;
    }
    Some(col_names.into_iter().zip(vals).collect())
}

fn build_named_agg_expr(
    header: &GroupbyLoop<'_>,
    pairs: &[(String, PyNode<'_>)],
) -> Option<String> {
    let GroupbyLoop {
        df_text,
        column_expr,
        column,
        key_var,
        part_var,
    } = header;
    if pairs.first()?.1.text() != *key_var {
        return None;
    }
    let mut first_agg_col = None;
    let mut parsed: Vec<(&str, Option<&str>, &str)> = Vec::new();
    let mut key_rename = None;
    for (out_name, expr) in pairs {
        let expr = *expr;
        if expr.text() == *key_var {
            if out_name != column {
                key_rename = Some(out_name);
            }
            continue;
        }
        if !is_valid_py_ident(out_name) {
            return None;
        }
        if expr.kind() == SynKind::Call
            && field_reads(expr, SynField::Function, "len")
            && call_args(expr)
                .is_some_and(|(p, k)| k.is_empty() && p.len() == 1 && p[0].text() == *part_var)
        {
            parsed.push((out_name, None, "size"));
            continue;
        }
        if expr.kind() == SynKind::Call
            && let Some(func) = attribute_callee(expr)
            && let Some(red) = func.field(SynField::Attribute).map(PyNode::text)
            && is_pandas_reduction(red)
            && call_args(expr).is_some_and(|(p, k)| p.is_empty() && k.is_empty())
            && let Some(sub) = field_of_kind(func, SynField::Object, SynKind::Subscript)
            && field_reads(sub, SynField::Value, part_var)
        {
            let col_text = sub.field(SynField::Subscript)?.text();
            first_agg_col.get_or_insert(col_text);
            parsed.push((out_name, Some(col_text), red));
            continue;
        }
        return None;
    }
    if parsed.is_empty() {
        return None;
    }
    let fallback_col = first_agg_col.unwrap_or(column_expr);
    let agg_items: Vec<String> = parsed
        .into_iter()
        .map(|(name, col, red)| {
            let c = col.unwrap_or(fallback_col);
            format!("{name}=({c}, \"{red}\")")
        })
        .collect();
    let rename_suffix = match key_rename {
        Some(new_k) => format!(".rename(columns={{{column_expr}: \"{new_k}\"}})"),
        None => String::new(),
    };
    Some(format!(
        "{df_text}.groupby({column_expr}, as_index=False).agg({}){rename_suffix}",
        agg_items.join(", ")
    ))
}

fn is_np_where_call(node: PyNode<'_>) -> bool {
    node.kind() == SynKind::Call
        && node
            .field(SynField::Function)
            .is_some_and(|f| matches!(f.text(), "np.where" | "numpy.where"))
}

pub fn pandas_nested_np_where(call: PyNode<'_>) -> Option<Vec<Edit>> {
    if !is_np_where_call(call) {
        return None;
    }
    if call
        .parent()
        .filter(|p| p.kind() == SynKind::ArgumentList)
        .and_then(PyNode::parent)
        .is_some_and(is_np_where_call)
    {
        return None;
    }
    let (Some(np_alias), _) = split_callee(call.field(SynField::Function)?)? else {
        return None;
    };
    let mut conds = Vec::new();
    let mut choices = Vec::new();
    let mut current = call;
    let default_val = loop {
        let (pos, kw) = call_args(current)?;
        if !kw.is_empty() || pos.len() != 3 {
            return None;
        }
        if is_np_where_call(pos[1]) {
            return None;
        }
        conds.push(pos[0].text());
        choices.push(pos[1].text());
        if is_np_where_call(pos[2]) {
            current = pos[2];
        } else {
            break pos[2].text();
        }
    };
    if conds.len() < 2 {
        return None;
    }
    validate_edits(vec![replace(
        call.range(),
        format!(
            "{np_alias}.select([{}], [{}], default={default_val})",
            conds.join(", "),
            choices.join(", ")
        ),
    )])
}

fn extract_reassign_method_step(stmt: PyNode<'_>, df_name: &str) -> Option<String> {
    let assign = assignment_of(stmt)?;
    if assign.field(SynField::Left)?.text() != df_name {
        return None;
    }
    let rhs = field_of_kind(assign, SynField::Right, SynKind::Call)?;
    let func = attribute_callee(rhs)?;
    if func.field(SynField::Object)?.text() != df_name {
        return None;
    }
    if count_uses(rhs.field(SynField::Arguments)?, df_name) > 0 {
        return None;
    }
    let attr = func.field(SynField::Attribute)?;
    Some(format!(
        ".{}",
        &stmt.source()[attr.range().start..rhs.range().end]
    ))
}

pub fn pandas_reassign_ladder(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    rewrite_df_ladder(matched, |stmt, df_name| {
        extract_reassign_method_step(stmt, df_name)
    })
}

pub fn pandas_groupby_apply_key(apply_call: PyNode<'_>) -> Option<Vec<Edit>> {
    if apply_call.kind() != SynKind::Call {
        return None;
    }
    let apply_fn = attribute_callee(apply_call)?;
    let gb_call = field_of_kind(apply_fn, SynField::Object, SynKind::Call)?;
    let (gb_pos, _) = call_args(gb_call)?;
    let by_node = *gb_pos.first()?;
    let keys: Vec<String> = if let Some(single) = python_string_literal(by_node) {
        vec![single]
    } else if matches!(by_node.kind(), SynKind::List | SynKind::Tuple) {
        let parsed: Option<Vec<String>> = by_node
            .named_children()
            .map(python_string_literal)
            .collect();
        parsed?
    } else {
        return None;
    };
    let (apply_pos, _) = call_args(apply_call)?;
    let lambda = apply_pos.iter().find(|n| n.kind() == SynKind::Lambda)?;
    let lambda_params = lambda.field(SynField::Parameters)?;
    let mut param_iter = lambda_params.named_children();
    let g_param = param_iter
        .next()
        .filter(|p| p.kind() == SynKind::Identifier)?
        .text();
    if param_iter.next().is_some() {
        return None;
    }
    let mut edits = Vec::new();
    for node in lambda.field(SynField::Body)?.dfs() {
        let Some(base_sub) = extract_key_lookup_base(node) else {
            continue;
        };
        if base_sub.kind() != SynKind::Subscript || !field_reads(base_sub, SynField::Value, g_param)
        {
            continue;
        }
        let Some(col_key) = base_sub
            .field(SynField::Subscript)
            .and_then(python_string_literal)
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
        edits.push(replace(node.range(), repl));
    }
    validate_edits(edits)
}

fn extract_key_lookup_base(node: PyNode<'_>) -> Option<PyNode<'_>> {
    if node.kind() != SynKind::Subscript || node.field(SynField::Subscript)?.text() != "0" {
        return None;
    }
    let target = node.field(SynField::Value)?;
    match target.kind() {
        SynKind::Attribute => {
            let attr = target.field(SynField::Attribute)?.text();
            matches!(attr, "iloc" | "iat" | "values")
                .then(|| target.field(SynField::Object))
                .flatten()
        }
        SynKind::Call => {
            let fn_node = attribute_callee(target)?;
            let attr = fn_node.field(SynField::Attribute)?.text();
            let (p, k) = call_args(target)?;
            (matches!(attr, "to_numpy" | "unique") && p.is_empty() && k.is_empty())
                .then(|| fn_node.field(SynField::Object))
                .flatten()
        }
        _ => None,
    }
}

fn translate_pure_arith(
    node: PyNode<'_>,
    resolve: &impl Fn(PyNode<'_>) -> Option<String>,
    forbidden: &[&str],
) -> Option<String> {
    if let Some(mapped) = resolve(node) {
        return Some(mapped);
    }
    match node.kind() {
        SynKind::ParenthesizedExpression => {
            let inner = node.named_children().next()?;
            Some(format!(
                "({})",
                translate_pure_arith(inner, resolve, forbidden)?
            ))
        }
        SynKind::BinaryOperator => {
            let left = node.field(SynField::Left)?;
            let right = node.field(SynField::Right)?;
            let op = text_between(left, right);
            if !matches!(
                op,
                "+" | "-" | "*" | "/" | "//" | "%" | "**" | "&" | "|" | "^"
            ) {
                return None;
            }
            let l = translate_pure_arith(left, resolve, forbidden)?;
            let r = translate_pure_arith(right, resolve, forbidden)?;
            Some(format!("{l} {op} {r}"))
        }
        SynKind::UnaryOperator => {
            let arg = node.field(SynField::Argument)?;
            let op = node.source()[node.range().start..arg.range().start].trim();
            if !matches!(op, "+" | "-" | "~") {
                return None;
            }
            let inner = translate_pure_arith(arg, resolve, forbidden)?;
            Some(format!("{op}{inner}"))
        }
        SynKind::ComparisonOperator => {
            let parts: Vec<PyNode<'_>> = node.named_children().collect();
            if parts.len() != 2 {
                return None;
            }
            let op = text_between(parts[0], parts[1]);
            if !matches!(op, "==" | "!=" | "<" | "<=" | ">" | ">=") {
                return None;
            }
            let l = translate_pure_arith(parts[0], resolve, forbidden)?;
            let r = translate_pure_arith(parts[1], resolve, forbidden)?;
            Some(format!("{l} {op} {r}"))
        }
        SynKind::Integer | SynKind::Float | SynKind::True | SynKind::False | SynKind::String => {
            Some(node.text().to_owned())
        }
        SynKind::Identifier => {
            let name = node.text();
            if forbidden.contains(&name) {
                return None;
            }
            Some(name.to_owned())
        }
        SynKind::Call => {
            let fn_text = node.field(SynField::Function)?.text();
            if fn_text != "abs" && !fn_text.starts_with("np.") && !fn_text.starts_with("numpy.") {
                return None;
            }
            let (pos, kw) = call_args(node)?;
            if !kw.is_empty() {
                return None;
            }
            let args: Option<Vec<String>> = pos
                .iter()
                .map(|a| translate_pure_arith(*a, resolve, forbidden))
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
    container: PyNode<'_>,
    resolve: &impl Fn(PyNode<'_>) -> Option<String>,
    forbidden: &[&str],
) -> Option<Vec<Edit>> {
    match container.kind() {
        SynKind::ListComprehension => {
            if container
                .named_children()
                .any(|n| n.kind() == SynKind::IfClause)
            {
                return None;
            }
            let vec_expr =
                translate_pure_arith(container.field(SynField::Body)?, resolve, forbidden)?;
            validate_edits(vec![replace(
                container.range(),
                format!("{}.tolist()", wrap_for_method(&vec_expr)),
            )])
        }
        SynKind::GeneratorExpression => {
            if container
                .named_children()
                .any(|n| n.kind() == SynKind::IfClause)
            {
                return None;
            }
            let parent = container.parent()?;
            let sum_call = if parent.kind() == SynKind::Call {
                parent
            } else if parent.kind() == SynKind::ArgumentList {
                parent.parent()?
            } else {
                return None;
            };
            if sum_call.kind() != SynKind::Call || !field_reads(sum_call, SynField::Function, "sum")
            {
                return None;
            }
            let vec_expr =
                translate_pure_arith(container.field(SynField::Body)?, resolve, forbidden)?;
            validate_edits(vec![replace(
                sum_call.range(),
                format!("{}.sum()", wrap_for_method(&vec_expr)),
            )])
        }
        SynKind::ForStatement => {
            let stmt = single_body_stmt(container.field(SynField::Body)?)?;
            if stmt.kind() != SynKind::ExpressionStatement {
                return None;
            }
            let inner = stmt.named_children().next()?;
            if inner.kind() == SynKind::AugmentedAssignment {
                let lhs = inner.field(SynField::Left)?;
                let rhs = inner.field(SynField::Right)?;
                let op = text_between(lhs, rhs);
                if op != "+=" {
                    return None;
                }
                let vec_expr = translate_pure_arith(rhs, resolve, forbidden)?;
                return validate_edits(vec![replace(
                    container.range(),
                    format!("{} += {}.sum()", lhs.text(), wrap_for_method(&vec_expr)),
                )]);
            }
            if inner.kind() == SynKind::Call
                && let Some((Some(out), attr)) =
                    inner.field(SynField::Function).and_then(split_callee)
                && attr == "append"
            {
                let (pos, kw) = call_args(inner)?;
                if !kw.is_empty() || pos.len() != 1 {
                    return None;
                }
                let vec_expr = translate_pure_arith(pos[0], resolve, forbidden)?;
                return validate_edits(vec![replace(
                    container.range(),
                    format!("{out}.extend({}.tolist())", wrap_for_method(&vec_expr)),
                )]);
            }
            None
        }
        _ => None,
    }
}

pub fn pandas_index_loop(container: PyNode<'_>) -> Option<Vec<Edit>> {
    let (label_var, iter_expr) = if container.kind() == SynKind::ForStatement {
        (
            field_of_kind(container, SynField::Left, SynKind::Identifier)?.text(),
            container.field(SynField::Right)?,
        )
    } else {
        let mut clauses = container
            .named_children()
            .filter(|n| matches!(n.kind(), SynKind::ForInClause | SynKind::IfClause));
        let clause = clauses
            .next()
            .filter(|c| c.kind() == SynKind::ForInClause)?;
        if clauses.next().is_some() {
            return None;
        }
        (
            field_of_kind(clause, SynField::Left, SynKind::Identifier)?.text(),
            clause.field(SynField::Right)?,
        )
    };
    if iter_expr.kind() != SynKind::Attribute
        || iter_expr.field(SynField::Attribute)?.text() != "index"
    {
        return None;
    }
    let df_text = iter_expr.field(SynField::Object)?.text();
    let resolve = |n: PyNode<'_>| -> Option<String> {
        if n.kind() != SynKind::Subscript {
            return None;
        }
        let val = n.field(SynField::Value)?;
        let subs: Vec<PyNode<'_>> = n.field_children(SynField::Subscript).collect();
        if subs.len() == 2
            && subs[0].text() == label_var
            && val.kind() == SynKind::Attribute
            && field_reads(val, SynField::Object, df_text)
            && val
                .field(SynField::Attribute)
                .is_some_and(|a| matches!(a.text(), "loc" | "at"))
        {
            return Some(format!("{df_text}[{}]", subs[1].text()));
        }
        if subs.len() == 1
            && subs[0].text() == label_var
            && val.kind() == SynKind::Subscript
            && field_reads(val, SynField::Value, df_text)
        {
            return Some(val.text().to_owned());
        }
        None
    };
    if container.kind() == SynKind::ForStatement
        && let Some(stmt) = single_body_stmt(container.field(SynField::Body)?)
        && stmt.kind() == SynKind::ExpressionStatement
        && let Some(assign) = stmt
            .named_children()
            .next()
            .filter(|n| n.kind() == SynKind::Assignment)
        && let Some(lhs_col) = resolve(assign.field(SynField::Left)?)
    {
        let rhs_vec = translate_pure_arith(assign.field(SynField::Right)?, &resolve, &[label_var])?;
        return validate_edits(vec![replace(
            container.range(),
            format!("{lhs_col} = {rhs_vec}"),
        )]);
    }
    rewrite_vectorized_loop_or_comp(container, &resolve, &[label_var])
}

pub fn pandas_named_agg_lambda(lambda: PyNode<'_>) -> Option<Vec<Edit>> {
    if lambda.kind() != SynKind::Lambda {
        return None;
    }
    let lambda_params = lambda.field(SynField::Parameters)?;
    let mut p_iter = lambda_params.named_children();
    let param = p_iter
        .next()
        .filter(|p| p.kind() == SynKind::Identifier)?
        .text();
    if p_iter.next().is_some() {
        return None;
    }
    let body = field_of_kind(lambda, SynField::Body, SynKind::Call)?;
    let (b_pos, b_kw) = call_args(body)?;
    if !b_pos.is_empty() || !b_kw.is_empty() {
        return None;
    }
    let b_fn = attribute_callee(body)?;
    let red = b_fn.field(SynField::Attribute)?.text();
    if !is_pandas_reduction(red) {
        return None;
    }
    let receiver = b_fn.field(SynField::Object)?;
    if receiver.kind() == SynKind::Identifier && receiver.text() == param {
        return validate_edits(vec![replace(lambda.range(), format!("\"{red}\""))]);
    }
    hoist_named_agg_lambda(lambda, receiver, param, red)
}

fn hoist_named_agg_lambda(
    lambda: PyNode<'_>,
    receiver: PyNode<'_>,
    param: &str,
    red: &str,
) -> Option<Vec<Edit>> {
    let tuple = lambda.parent().filter(|p| p.kind() == SynKind::Tuple)?;
    let tup_items: Vec<PyNode<'_>> = tuple.named_children().collect();
    if tup_items.len() != 2 || tup_items[1] != lambda {
        return None;
    }
    let col_node = tup_items[0];
    let kwarg = tuple
        .parent()
        .filter(|p| p.kind() == SynKind::KeywordArgument)?;
    let out_name = kwarg.field(SynField::Name)?.text();
    let agg_call = kwarg
        .parent()?
        .parent()
        .filter(|p| p.kind() == SynKind::Call)?;
    let agg_fn = attribute_callee(agg_call)?;
    let gb_call = field_of_kind(agg_fn, SynField::Object, SynKind::Call)?;
    let gb_fn = attribute_callee(gb_call)?;
    if gb_fn.field(SynField::Attribute)?.text() != "groupby" {
        return None;
    }
    let df_node = gb_fn.field(SynField::Object)?;
    let inner = if receiver.kind() == SynKind::ParenthesizedExpression {
        receiver.named_children().next()?
    } else {
        receiver
    };
    let use_lambda = df_node.kind() != SynKind::Identifier;
    let base_ref = if use_lambda { "_d" } else { df_node.text() };
    let resolve = |n: PyNode<'_>| -> Option<String> {
        is_use(n, param).then(|| format!("{base_ref}[{}]", col_node.text()))
    };
    let hoisted_expr = translate_pure_arith(inner, &resolve, &[param])?;
    let assign_val = if use_lambda {
        format!("lambda _d: {hoisted_expr}")
    } else {
        hoisted_expr
    };
    let tmp_col = fresh_name(lambda, &format!("_{out_name}"));
    validate_edits(vec![
        insert(
            df_node.range().end,
            format!(".assign({tmp_col}={assign_val})"),
        ),
        replace(col_node.range(), format!("\"{tmp_col}\"")),
        replace(lambda.range(), format!("\"{red}\"")),
    ])
}

pub fn pandas_numpy_round_trip(func: PyNode<'_>) -> Option<Vec<Edit>> {
    if func.kind() != SynKind::FunctionDefinition {
        return None;
    }
    if !accepts_new_names(func) {
        return None;
    }
    let body = func.field(SynField::Body)?;
    let mut arrays = BTreeSet::new();
    let mut strip_edits = Vec::new();
    let mut common_df: Option<&str> = None;
    for stmt in body.named_children() {
        if stmt.kind() != SynKind::ExpressionStatement {
            continue;
        }
        let Some(assign) = stmt
            .named_children()
            .next()
            .filter(|n| n.kind() == SynKind::Assignment)
        else {
            continue;
        };
        let Some(lhs) = field_of_kind(assign, SynField::Left, SynKind::Identifier) else {
            continue;
        };
        let Some(rhs) = field_of_kind(assign, SynField::Right, SynKind::Call) else {
            continue;
        };
        let Some(r_fn) = attribute_callee(rhs) else {
            continue;
        };
        if !field_reads(r_fn, SynField::Attribute, "to_numpy") {
            continue;
        }
        let Some((pos, kw)) = call_args(rhs) else {
            continue;
        };
        if !pos.is_empty() || !kw.is_empty() {
            continue;
        }
        let Some(obj) = r_fn.field(SynField::Object) else {
            continue;
        };
        let Some(root_df) = root_object_ident(obj) else {
            continue;
        };
        if *common_df.get_or_insert(root_df) != root_df {
            continue;
        }
        let var = lhs.text();
        if !var_only_used_in_arith(body, lhs) {
            continue;
        }
        arrays.insert(var);
        strip_edits.push(delete(obj.range().end..rhs.range().end));
    }
    if strip_edits.len() < 3 {
        return None;
    }
    for node in body.dfs() {
        if node.kind() == SynKind::Assignment
            && let Some(left) = field_of_kind(node, SynField::Left, SynKind::Identifier)
            && node
                .field(SynField::Right)?
                .dfs()
                .any(|n| n.kind() == SynKind::Identifier && arrays.contains(n.text()))
        {
            arrays.insert(left.text());
        }
        if node.kind() == SynKind::Subscript && arrays.contains(node.field(SynField::Value)?.text())
        {
            return None;
        }
    }
    validate_edits(strip_edits)
}

fn root_object_ident(node: PyNode<'_>) -> Option<&str> {
    let mut cur = node;
    loop {
        let next = match cur.kind() {
            SynKind::Identifier => return Some(cur.text()),
            SynKind::Subscript => cur.field(SynField::Value)?,
            SynKind::Attribute => cur.field(SynField::Object)?,
            SynKind::Call => cur.field(SynField::Function)?,
            _ => return None,
        };
        cur = next;
    }
}

fn var_only_used_in_arith(body: PyNode<'_>, target: PyNode<'_>) -> bool {
    let mut uses = 0usize;
    for node in body.dfs() {
        if !is_use(node, target.text()) || node == target {
            continue;
        }
        uses += 1;
        let Some(parent) = node.parent() else {
            return false;
        };
        let ok = matches!(
            parent.kind(),
            SynKind::BinaryOperator
                | SynKind::UnaryOperator
                | SynKind::ComparisonOperator
                | SynKind::ParenthesizedExpression
                | SynKind::Assignment
        );
        if !ok {
            return false;
        }
    }
    uses > 0
}

pub fn pandas_pickle_hdf_roundtrip(call: PyNode<'_>) -> Option<Vec<Edit>> {
    if call.kind() != SynKind::Call {
        return None;
    }
    let func = attribute_callee(call)?;
    let attr_name = func.field(SynField::Attribute)?.text();
    let is_hdf = match attr_name {
        "to_pickle" => false,
        "to_hdf" => true,
        _ => return None,
    };
    let (w_pos, w_kw) = call_args(call)?;
    let path_node = *w_pos.first()?;
    let path_text = path_node.text();
    let hdf_key = if is_hdf {
        if w_pos.len() > 2 || w_kw.iter().any(|(k, _)| *k != "key") {
            return None;
        }
        let key_node = w_pos.get(1).copied().or_else(|| find_kw(&w_kw, "key"))?;
        Some(python_string_literal(key_node)?)
    } else {
        if w_pos.len() != 1 || !w_kw.is_empty() {
            return None;
        }
        None
    };
    let scope = enclosing_scope(call);
    if !accepts_new_names(scope) {
        return None;
    }
    let exts: &[&str] = if is_hdf {
        &[".hdf5", ".hdf", ".h5"]
    } else {
        &[".pickle", ".pkl"]
    };
    let renamed_path = renamed_storage_path_text(path_node, exts);
    let write_obj = func.field(SynField::Object)?.text();
    let mut edits = vec![replace(
        call.range(),
        format!("{write_obj}.to_parquet({renamed_path})"),
    )];
    if !collect_paired_storage_reads(
        scope,
        call.range(),
        path_text,
        &renamed_path,
        hdf_key.as_deref(),
        &mut edits,
    )? {
        return None;
    }
    apply_storage_ext_renames(scope, path_node, exts, edits)
}

fn renamed_storage_path_text(path_node: PyNode<'_>, exts: &[&str]) -> String {
    if let Some(renamed) = replace_literal_ext(path_node, exts) {
        return renamed;
    }
    if path_node.kind() == SynKind::Identifier {
        return path_node.text().to_owned();
    }
    let mut sub_edits: Vec<(Range<usize>, String)> = path_node
        .dfs()
        .filter_map(|lit| replace_literal_ext(lit, exts).map(|renamed| (lit.range(), renamed)))
        .collect();
    if sub_edits.is_empty() {
        return path_node.text().to_owned();
    }
    sub_edits.sort_by_key(|(r, _)| (r.start, r.end));
    if sub_edits.windows(2).any(|w| w[0].0.end > w[1].0.start) {
        return path_node.text().to_owned();
    }
    replace_ranges(path_node.source(), path_node.range(), &sub_edits)
}

fn collect_paired_storage_reads(
    scope: PyNode<'_>,
    write_range: Range<usize>,
    path_text: &str,
    renamed_path: &str,
    hdf_key: Option<&str>,
    edits: &mut Vec<Edit>,
) -> Option<bool> {
    let expected_read = if hdf_key.is_some() {
        "read_hdf"
    } else {
        "read_pickle"
    };
    let mut found_read = false;
    for node in scope.dfs() {
        if node.kind() != SynKind::Call || node.range() == write_range {
            continue;
        }
        let Some(f) = attribute_callee(node) else {
            continue;
        };
        let Some(a) = f.field(SynField::Attribute) else {
            continue;
        };
        if hdf_key.is_some() && a.text() == "to_hdf" {
            let (p, k) = call_args(node)?;
            if p.first().is_some_and(|x| x.text() == path_text) {
                let other_key = p
                    .get(1)
                    .copied()
                    .or_else(|| find_kw(&k, "key"))
                    .and_then(python_string_literal);
                if other_key.as_deref() != hdf_key {
                    return None;
                }
            }
        }
        if a.text() != expected_read {
            continue;
        }
        let (r_pos, r_kw) = call_args(node)?;
        if r_pos.first().is_none_or(|p| p.text() != path_text) {
            continue;
        }
        if let Some(expected_k) = hdf_key {
            if r_pos.len() > 2 || r_kw.iter().any(|(k, _)| *k != "key") {
                return None;
            }
            let r_key = r_pos
                .get(1)
                .copied()
                .or_else(|| find_kw(&r_kw, "key"))
                .and_then(python_string_literal);
            if r_key.as_deref() != Some(expected_k) {
                return None;
            }
        } else if r_pos.len() != 1 || !r_kw.is_empty() {
            return None;
        }
        found_read = true;
        let pd_obj = f.field(SynField::Object)?.text();
        edits.push(replace(
            node.range(),
            format!("{pd_obj}.read_parquet({renamed_path})"),
        ));
    }
    Some(found_read)
}

fn apply_storage_ext_renames(
    scope: PyNode<'_>,
    path_node: PyNode<'_>,
    exts: &[&str],
    mut edits: Vec<Edit>,
) -> Option<Vec<Edit>> {
    let mut ext_edits = Vec::new();
    rename_scope_path_ext(scope, path_node, exts, &mut ext_edits);
    let calls: Vec<Range<usize>> = edits.iter().map(range_of).collect();
    edits.extend(ext_edits.into_iter().filter(|edit| {
        let range = range_of(edit);
        !calls
            .iter()
            .any(|call| call.start <= range.start && range.end <= call.end)
    }));
    dedup_edits(edits)
}

pub fn pandas_query_string(call: PyNode<'_>) -> Option<Vec<Edit>> {
    if call.kind() != SynKind::Call {
        return None;
    }
    let (pos, kw) = call_args(call)?;
    if !kw.is_empty() || pos.len() != 1 {
        return None;
    }
    let query_text = python_string_literal(pos[0])?;
    if query_text.contains('@') || query_text.contains('`') {
        return None;
    }
    let translated = translate_query(&query_text, pandas_alias(call))?;
    let df_expr = call
        .field(SynField::Function)?
        .field(SynField::Object)?
        .text();
    validate_edits(vec![replace(
        call.range(),
        format!("{df_expr}.loc[{translated}]"),
    )])
}

/// Translates the text of a query. Python lets an expression go on over lines only in brackets, but
/// a query can also break its line after an operator.
fn translate_query(query: &str, pd_alias: &str) -> Option<String> {
    let query = query.trim();
    let is_complete = |code: &str| SyntaxView::parse(code).error_count() == 0;
    if query
        .match_indices('\n')
        .any(|(at, _)| is_complete(query[..at].trim_end()))
    {
        return None;
    }
    let spans_lines = query.contains('\n');
    let code = if spans_lines {
        format!("({query})")
    } else {
        query.to_owned()
    };
    let view = SyntaxView::parse(&code);
    if view.error_count() > 0 {
        return None;
    }
    let mut statements = view.root(&code).named_children();
    let first = statements
        .next()
        .filter(|statement| statement.kind() == SynKind::ExpressionStatement)?;
    if statements.next().is_some() {
        return None;
    }
    let mut expr = first.named_children().next()?;
    if spans_lines {
        expr = expr.named_children().next()?;
    }
    translate_query_expr(expr, pd_alias)
}

fn translate_query_expr(node: PyNode<'_>, pd_alias: &str) -> Option<String> {
    match node.kind() {
        SynKind::ParenthesizedExpression
        | SynKind::BooleanOperator
        | SynKind::NotOperator
        | SynKind::ComparisonOperator => {
            let recurse = |n: PyNode<'_>| translate_query_expr(n, pd_alias);
            translate_boolean_expr(node, &recurse, &recurse)
        }
        SynKind::BinaryOperator => {
            let left = node.field(SynField::Left)?;
            let right = node.field(SynField::Right)?;
            let op = text_between(left, right);
            if !matches!(
                op,
                "+" | "-" | "*" | "/" | "//" | "%" | "**" | "&" | "|" | "^"
            ) {
                return None;
            }
            let l = translate_query_expr(left, pd_alias)?;
            let r = translate_query_expr(right, pd_alias)?;
            Some(format!("{l} {op} {r}"))
        }
        SynKind::UnaryOperator => {
            let arg = node.field(SynField::Argument)?;
            let op = node.source()[node.range().start..arg.range().start].trim();
            if !matches!(op, "+" | "-" | "~") {
                return None;
            }
            let inner = translate_query_expr(arg, pd_alias)?;
            Some(format!("{op}{inner}"))
        }
        SynKind::Identifier => {
            let name = node.text();
            if matches!(name, "True" | "False" | "None") {
                Some(name.to_owned())
            } else {
                Some(format!("{pd_alias}.col(\"{name}\")"))
            }
        }
        SynKind::Integer
        | SynKind::Float
        | SynKind::String
        | SynKind::True
        | SynKind::False
        | SynKind::NoneLiteral
        | SynKind::List
        | SynKind::Tuple => Some(node.text().to_owned()),
        _ => None,
    }
}

pub fn pandas_read_csv_converters(call: PyNode<'_>) -> Option<Vec<Edit>> {
    let editor = CallEditor::new(call)?;
    let conv_kw = editor.keyword("converters")?;
    let dict = field_of_kind(conv_kw, SynField::Value, SynKind::Dictionary)?;
    let mut dtype_entries = Vec::new();
    let mut str_assigns = Vec::new();
    for pair in dict.named_children() {
        if pair.kind() != SynKind::Pair {
            return None;
        }
        let key_node = pair.field(SynField::Key)?;
        let col_name = python_string_literal(key_node)?;
        let val = pair.field(SynField::Value)?;
        let val_text = val.text();
        if is_scalar_dtype_expr(val_text) {
            dtype_entries.push(format!("{}: {val_text}", key_node.text()));
        } else {
            if !matches!(editor.value("dtype")?.text(), "str" | "object") {
                return None;
            }
            let method = extract_str_converter(val)?;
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
    if !dtype_entries.is_empty() && editor.keyword("dtype").is_some() {
        return None;
    }
    let mut edits = Vec::new();
    if dtype_entries.is_empty() {
        edits.push(editor.remove_keyword("converters")?);
    } else {
        edits.push(replace(
            conv_kw.range(),
            format!("dtype={{{}}}", dtype_entries.join(", ")),
        ));
    }
    if !str_assigns.is_empty() {
        edits.push(insert(
            call.range().end,
            format!(".assign({})", str_assigns.join(", ")),
        ));
    }
    validate_edits(edits)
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

fn is_plain_str_method(name: &str) -> bool {
    matches!(
        name,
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
}

fn extract_str_converter(node: PyNode<'_>) -> Option<String> {
    let text = node.text();
    if let Some(m) = text.strip_prefix("str.")
        && is_plain_str_method(m)
    {
        return Some(format!("{m}()"));
    }
    if node.kind() == SynKind::Lambda {
        let params = node.field(SynField::Parameters)?;
        let mut iter = params.named_children();
        let p = iter
            .next()
            .filter(|n| n.kind() == SynKind::Identifier)?
            .text();
        if iter.next().is_some() {
            return None;
        }
        let body = field_of_kind(node, SynField::Body, SynKind::Call)?;
        let fn_attr = attribute_callee(body)?;
        if fn_attr.field(SynField::Object)?.text() != p {
            return None;
        }
        let m = fn_attr.field(SynField::Attribute)?.text();
        let args = body.field(SynField::Arguments)?;
        if is_plain_str_method(m) && count_uses(args, p) == 0 {
            return Some(format!("{m}{}", args.text()));
        }
    }
    None
}

pub fn pandas_repeat_rows_cross_merge(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let pd_alias = pandas_alias(matched);
    if let Some((frame_name, n_expr, out_name, stmt1)) = extract_repeat_reset_stmt(matched)
        && let Some(stmt2) = stmt1
            .next()
            .filter(|n| n.kind() == SynKind::ExpressionStatement)
        && let Some(assign2) = stmt2
            .named_children()
            .next()
            .filter(|n| n.kind() == SynKind::Assignment)
        && let Some(lhs2) = field_of_kind(assign2, SynField::Left, SynKind::Subscript)
        && field_reads(lhs2, SynField::Value, out_name)
        && let Some(col_lit) = lhs2.field(SynField::Subscript)
        && python_string_literal(col_lit).is_some()
        && let Some(tile_call) = field_of_kind(assign2, SynField::Right, SynKind::Call)
        && let Some((Some(np_alias), tile_attr)) =
            tile_call.field(SynField::Function).and_then(split_callee)
        && matches!(np_alias, "np" | "numpy")
        && tile_attr == "tile"
        && let Some((t_pos, t_kw)) = call_args(tile_call)
        && t_kw.is_empty()
        && t_pos.len() == 2
        && (t_pos[0].text() == format!("{np_alias}.arange({n_expr})")
            || t_pos[0].text() == format!("range({n_expr})"))
        && t_pos[1].text() == format!("len({frame_name})")
    {
        return validate_edits(vec![replace(
            stmt1.range().start..stmt2.range().end,
            format!(
                "{out_name} = {frame_name}.merge({pd_alias}.DataFrame({{{}: {np_alias}.arange({n_expr})}}), how=\"cross\")",
                col_lit.text()
            ),
        )]);
    }
    let (frame_name, n_expr) = extract_standalone_repeat_loc(matched)?;
    validate_edits(vec![replace(
        matched.range(),
        format!(
            "{frame_name}.merge({pd_alias}.DataFrame({{\"position\": range({n_expr})}}), how=\"cross\")"
        ),
    )])
}

/// `frame`, `n` and the receiver of `repeat` in `frame.loc[receiver.repeat(n)]`.
fn repeat_loc_parts(sub: PyNode<'_>) -> Option<(&str, PyNode<'_>, PyNode<'_>)> {
    if sub.kind() != SynKind::Subscript {
        return None;
    }
    let loc_attr = field_of_kind(sub, SynField::Value, SynKind::Attribute)?;
    if loc_attr.field(SynField::Attribute)?.text() != "loc" {
        return None;
    }
    let repeat_call = field_of_kind(sub, SynField::Subscript, SynKind::Call)?;
    let rep_fn = attribute_callee(repeat_call)?;
    if rep_fn.field(SynField::Attribute)?.text() != "repeat" {
        return None;
    }
    let (rep_pos, rep_kw) = call_args(repeat_call)?;
    if !rep_kw.is_empty() || rep_pos.len() != 1 {
        return None;
    }
    let frame = loc_attr.field(SynField::Object)?.text();
    Some((frame, rep_pos[0], rep_fn.field(SynField::Object)?))
}

fn extract_standalone_repeat_loc(sub: PyNode<'_>) -> Option<(&str, &str)> {
    let (frame_name, count, index) = repeat_loc_parts(sub)?;
    let repeats_own_index = index.kind() == SynKind::Attribute
        && field_reads(index, SynField::Attribute, "index")
        && field_reads(index, SynField::Object, frame_name);
    (repeats_own_index && matches!(count.kind(), SynKind::Integer | SynKind::Identifier))
        .then(|| (frame_name, count.text()))
}

fn extract_repeat_reset_stmt(sub: PyNode<'_>) -> Option<(&str, &str, &str, PyNode<'_>)> {
    let (frame_name, count, _) = repeat_loc_parts(sub)?;
    let reset_attr = sub.parent().filter(|p| p.kind() == SynKind::Attribute)?;
    if reset_attr.field(SynField::Attribute)?.text() != "reset_index" {
        return None;
    }
    let reset_call = reset_attr.parent().filter(|p| p.kind() == SynKind::Call)?;
    let (reset_pos, reset_kw) = call_args(reset_call)?;
    if !reset_pos.is_empty() || find_kw(&reset_kw, "drop").is_none_or(|v| v.text() != "True") {
        return None;
    }
    let assign1 = reset_call
        .parent()
        .filter(|p| p.kind() == SynKind::Assignment)?;
    let out_name = field_of_kind(assign1, SynField::Left, SynKind::Identifier)?.text();
    let stmt1 = assign1
        .parent()
        .filter(|p| p.kind() == SynKind::ExpressionStatement)?;
    Some((frame_name, count.text(), out_name, stmt1))
}

/// What a loop over the rows of a frame binds. Loops over `iterrows()` have no rewrite.
enum RowIter<'t> {
    Itertuples { row_var: &'t str },
    Records { row_var: &'t str },
    RangeLen { idx_var: &'t str },
}

fn loop_container_from_parent(parent: PyNode<'_>) -> Option<(PyNode<'_>, PyNode<'_>)> {
    match parent.kind() {
        SynKind::ForStatement => Some((parent, parent.field(SynField::Left)?)),
        SynKind::ForInClause => {
            let comp = parent.parent()?;
            if comp
                .named_children()
                .filter(|c| c.kind() == SynKind::ForInClause)
                .count()
                != 1
            {
                return None;
            }
            Some((comp, parent.field(SynField::Left)?))
        }
        _ => None,
    }
}

pub fn pandas_row_loop(node: PyNode<'_>) -> Option<Vec<Edit>> {
    let (container, left, right) = if node.kind() == SynKind::ForStatement {
        (
            node,
            node.field(SynField::Left)?,
            node.field(SynField::Right)?,
        )
    } else {
        let parent = node.parent()?;
        let (container, left) = loop_container_from_parent(parent)?;
        (container, left, parent.field(SynField::Right)?)
    };
    let (df_text, kind) = classify_row_iter(left, right)?;
    if container.kind() == SynKind::GeneratorExpression {
        return None;
    }
    let (RowIter::Itertuples { row_var: bound }
    | RowIter::Records { row_var: bound }
    | RowIter::RangeLen { idx_var: bound }) = kind;
    let resolve = |n: PyNode<'_>| resolve_row_access(n, df_text, &kind);
    rewrite_vectorized_loop_or_comp(container, &resolve, &[bound])
}

fn classify_row_iter<'t>(left: PyNode<'t>, right: PyNode<'t>) -> Option<(&'t str, RowIter<'t>)> {
    if right.kind() != SynKind::Call {
        return None;
    }
    let func = right.field(SynField::Function)?;
    if func.text() == "range" {
        let (pos, kw) = call_args(right)?;
        if !kw.is_empty() || pos.len() != 1 || pos[0].kind() != SynKind::Call {
            return None;
        }
        if pos[0].field(SynField::Function)?.text() != "len" {
            return None;
        }
        let (l_pos, l_kw) = call_args(pos[0])?;
        if !l_kw.is_empty() || l_pos.len() != 1 || left.kind() != SynKind::Identifier {
            return None;
        }
        return Some((
            l_pos[0].text(),
            RowIter::RangeLen {
                idx_var: left.text(),
            },
        ));
    }
    let (Some(df_text), method) = split_callee(func)? else {
        return None;
    };
    if left.kind() != SynKind::Identifier {
        return None;
    }
    let row_var = left.text();
    match method {
        "itertuples" => Some((df_text, RowIter::Itertuples { row_var })),
        "to_dict" => Some((df_text, RowIter::Records { row_var })),
        _ => None,
    }
}

fn resolve_row_access(node: PyNode<'_>, df_text: &str, kind: &RowIter<'_>) -> Option<String> {
    match kind {
        RowIter::Records { row_var } => {
            if node.kind() == SynKind::Subscript
                && field_reads(node, SynField::Value, row_var)
                && let Some(sub) = node.field(SynField::Subscript)
                && python_string_literal(sub).is_some()
            {
                return Some(format!("{df_text}[{}]", sub.text()));
            }
            None
        }
        RowIter::Itertuples { row_var } => {
            if node.kind() == SynKind::Attribute
                && field_reads(node, SynField::Object, row_var)
                && let Some(attr) = node.field(SynField::Attribute)
                && attr.text() != "Index"
            {
                return Some(format!("{df_text}[\"{}\"]", attr.text()));
            }
            None
        }
        RowIter::RangeLen { idx_var } => {
            if node.kind() == SynKind::Subscript
                && let Some(sub) = node.field(SynField::Subscript)
                && python_string_literal(sub).is_some()
                && let Some(val) = field_of_kind(node, SynField::Value, SynKind::Subscript)
                && field_reads(val, SynField::Subscript, idx_var)
                && let Some(iloc) = field_of_kind(val, SynField::Value, SynKind::Attribute)
                && field_reads(iloc, SynField::Object, df_text)
                && field_reads(iloc, SynField::Attribute, "iloc")
            {
                return Some(format!("{df_text}[{}]", sub.text()));
            }
            if node.kind() == SynKind::Subscript
                && field_reads(node, SynField::Subscript, idx_var)
                && let Some(val) = node.field(SynField::Value)
                && let Some(col_sub) = match val.kind() {
                    SynKind::Attribute if field_reads(val, SynField::Attribute, "iloc") => {
                        field_of_kind(val, SynField::Object, SynKind::Subscript)
                    }
                    SynKind::Subscript => Some(val),
                    _ => None,
                }
                && field_reads(col_sub, SynField::Value, df_text)
                && col_sub
                    .field(SynField::Subscript)
                    .and_then(python_string_literal)
                    .is_some()
            {
                return Some(col_sub.text().to_owned());
            }
            None
        }
    }
}

pub fn pandas_zip_over_columns(zip_call: PyNode<'_>) -> Option<Vec<Edit>> {
    if zip_call.kind() != SynKind::Call {
        return None;
    }
    let (pos, kw) = call_args(zip_call)?;
    if pos.is_empty() || kw.iter().any(|(k, _)| *k != "strict") {
        return None;
    }
    let parent = zip_call.parent()?;
    let (container, left) = loop_container_from_parent(parent)?;
    let vars: Vec<PyNode<'_>> = if left.kind() == SynKind::Identifier {
        vec![left]
    } else if matches!(left.kind(), SynKind::PatternList | SynKind::TuplePattern) {
        left.named_children().collect()
    } else {
        return None;
    };
    if vars.len() != pos.len() || vars.iter().any(|v| v.kind() != SynKind::Identifier) {
        return None;
    }
    let columns: BTreeMap<&str, &str> = vars
        .iter()
        .zip(&pos)
        .map(|(var, column)| (var.text(), strip_column_array_suffix(*column)))
        .collect();
    let resolve = |n: PyNode<'_>| {
        (n.kind() == SynKind::Identifier)
            .then(|| columns.get(n.text()))
            .flatten()
            .map(|column| (*column).to_owned())
    };
    let forbidden: Vec<&str> = columns.keys().copied().collect();
    rewrite_vectorized_loop_or_comp(container, &resolve, &forbidden)
}

fn strip_column_array_suffix(arg: PyNode<'_>) -> &str {
    if arg.kind() == SynKind::Attribute
        && field_reads(arg, SynField::Attribute, "values")
        && let Some(obj) = arg.field(SynField::Object)
    {
        return obj.text();
    }
    if arg.kind() == SynKind::Call
        && let Some(func) = attribute_callee(arg)
        && func
            .field(SynField::Attribute)
            .is_some_and(|a| matches!(a.text(), "to_numpy" | "tolist"))
        && call_args(arg).is_some_and(|(p, k)| p.is_empty() && k.is_empty())
        && let Some(obj) = func.field(SynField::Object)
    {
        return obj.text();
    }
    arg.text()
}

fn is_direct_groupby_agg(obj: PyNode<'_>, var_name: &str) -> bool {
    if obj.kind() != SynKind::Call {
        return false;
    }
    let Some(func) = attribute_callee(obj) else {
        return false;
    };
    let Some(method) = func.field(SynField::Attribute) else {
        return false;
    };
    let name = method.text();
    if !is_pandas_reduction(name)
        && !matches!(name, "agg" | "aggregate" | "quantile" | "sem" | "skew")
    {
        return false;
    }
    let Some(recv) = func.field(SynField::Object) else {
        return false;
    };
    if recv.kind() == SynKind::Identifier {
        return recv.text() == var_name;
    }
    if recv.kind() == SynKind::Subscript {
        return recv
            .field(SynField::Value)
            .is_some_and(|v| v.kind() == SynKind::Identifier && v.text() == var_name);
    }
    false
}

fn collect_groupby_reset_edits(body: PyNode<'_>, edits: &mut Vec<Edit>) {
    let mut gb_vars = Vec::new();
    for node in body.dfs() {
        if node.kind() != SynKind::Assignment {
            continue;
        }
        let Some(lhs) = field_of_kind(node, SynField::Left, SynKind::Identifier) else {
            continue;
        };
        let Some(rhs) = field_of_kind(node, SynField::Right, SynKind::Call) else {
            continue;
        };
        let Some(func) = rhs.field(SynField::Function) else {
            continue;
        };
        if leaf_name(func) == Some("groupby")
            && func
                .field(SynField::Object)
                .is_some_and(|obj| obj.kind() == SynKind::Identifier)
            && !rhs.text().contains("as_index")
        {
            gb_vars.push((lhs, rhs));
        }
    }
    for (target, gb_call) in gb_vars {
        let var_name = target.text();
        let mut resets = Vec::new();
        let mut covered = Vec::new();
        for node in body.dfs() {
            if node.kind() != SynKind::Call {
                continue;
            }
            let Some(func) = attribute_callee(node) else {
                continue;
            };
            if !field_reads(func, SynField::Attribute, "reset_index") {
                continue;
            }
            if call_args(node).is_none_or(|(p, k)| !p.is_empty() || !k.is_empty()) {
                continue;
            }
            let Some(obj) = func.field(SynField::Object) else {
                continue;
            };
            if is_direct_groupby_agg(obj, var_name) {
                covered.push(node);
                resets.push(delete(obj.range().end..node.range().end));
            }
        }
        let all_uses_covered = body
            .dfs()
            .filter(|n| is_use(*n, var_name) && *n != target)
            .all(|n| covered.iter().any(|call| call.holds(n)));
        if !resets.is_empty()
            && all_uses_covered
            && let Some(add_as_index) =
                CallEditor::new(gb_call).and_then(|call| call.add_keyword("as_index", "False"))
        {
            edits.push(add_as_index);
            edits.append(&mut resets);
        }
    }
}

fn is_drop_only_reset_index(call: PyNode<'_>) -> bool {
    let Some((pos, kw)) = call_args(call) else {
        return false;
    };
    pos.is_empty() && kw.len() == 1 && kw[0].0 == "drop" && kw[0].1.kind() == SynKind::True
}

pub fn pandas_repeated_reset_index(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    if matched.kind() != SynKind::FunctionDefinition {
        return None;
    }
    let body = matched.field(SynField::Body)?;
    let mut edits = Vec::new();
    collect_groupby_reset_edits(body, &mut edits);
    for node in body.dfs() {
        if node.kind() != SynKind::Call {
            continue;
        }
        let Some(func) = attribute_callee(node) else {
            continue;
        };
        if !field_reads(func, SynField::Attribute, "reset_index") {
            continue;
        }
        let Some(obj) = field_of_kind(func, SynField::Object, SynKind::Call) else {
            continue;
        };
        let Some(inner_fn) = callee_leaf(obj) else {
            continue;
        };
        if matches!(inner_fn, "sort_values" | "concat")
            && is_drop_only_reset_index(node)
            && let Some(add_ign) =
                CallEditor::new(obj).and_then(|call| call.add_keyword("ignore_index", "True"))
        {
            edits.push(add_ign);
            edits.push(delete(obj.range().end..node.range().end));
        }
    }
    validate_edits(edits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use xpd_fix::edit::splice;

    type Fixer = fn(PyNode<'_>) -> Option<Vec<Edit>>;

    /// Applies `fixer` to the first node of `kind` whose text starts with `start`.
    fn fixed(source: &str, kind: SynKind, start: &str, fixer: Fixer) -> Option<String> {
        let view = SyntaxView::parse(source);
        let node = view
            .root(source)
            .dfs()
            .find(|node| node.kind() == kind && node.text().starts_with(start))
            .expect("the code that the fixer gets");
        fixer(node).map(|edits| splice(source, &edits))
    }

    #[test]
    fn array_steps_before_a_named_step_return_frames() {
        let source = "make_pipeline(SimpleImputer(), StandardScaler(), Enc(cols=['a']))\n";
        assert_eq!(
            fixed(source, SynKind::Call, "Enc", chain_preceding_pandas_output).as_deref(),
            Some(
                "make_pipeline(SimpleImputer().set_output(transform=\"pandas\"), StandardScaler().set_output(transform=\"pandas\"), Enc(cols=['a']))\n"
            )
        );
        let source = "Pipeline([('a', SimpleImputer()), ('b', Enc(cols=['a']))])\n";
        assert_eq!(
            fixed(source, SynKind::Call, "Enc", chain_preceding_pandas_output).as_deref(),
            Some(
                "Pipeline([('a', SimpleImputer().set_output(transform=\"pandas\")), ('b', Enc(cols=['a']))])\n"
            )
        );
    }

    #[test]
    fn an_indicator_filter_becomes_an_anti_join() {
        let source = "def f(a, b):\n    m = a.merge(b, on='k', how='left', indicator=True)\n    return m[m['_merge'] == 'left_only']\n";
        assert_eq!(
            fixed(
                source,
                SynKind::ComparisonOperator,
                "m",
                pandas_merge_left_anti
            )
            .as_deref(),
            Some("def f(a, b):\n    m = a.merge(b, on='k', how=\"left_anti\")\n    return m\n")
        );
        let wrong_side = source.replace("'left_only'", "'right_only'");
        assert_eq!(
            fixed(
                &wrong_side,
                SynKind::ComparisonOperator,
                "m",
                pandas_merge_left_anti
            ),
            None
        );
    }

    #[test]
    fn echo_keywords_keep_statements_that_share_a_line() {
        let run = |body: &str| {
            let source = format!("def f(df, x):\n{body}    return df.assign(a=a, b=b, c=c)\n");
            fixed(
                &source,
                SynKind::Call,
                "df.assign",
                pandas_assign_echo_keywords,
            )
        };
        assert_eq!(
            run("    x = 1; a = x + 1\n    b = x + 2\n    c = x + 3\n"),
            None
        );
        assert_eq!(run("    a = x + 1; b = x + 2\n    c = x + 3\n"), None);
        assert_eq!(
            run("    a = x + 1; y = 2\n    b = x + 2\n    c = x + 3\n").as_deref(),
            Some(
                "def f(df, x):\n    a = x + 1; y = 2\n    return df.assign(a=a, b=x + 2, c=x + 3)\n"
            )
        );
        assert_eq!(
            run("    a = x + 1\n    b = x + 2\n    c = x + 3\n").as_deref(),
            Some("def f(df, x):\n    return df.assign(a=x + 1, b=x + 2, c=x + 3)\n")
        );
    }

    #[test]
    fn a_column_loop_becomes_one_expression() {
        for (source, kind, result) in [
            (
                "for c in cols:\n    df[f'{c}_z'] = df[c].fillna(0)\n",
                SynKind::ForStatement,
                Some("df[[f'{c}_z' for c in cols]] = df[cols].fillna(0).add_suffix(\"_z\")\n"),
            ),
            (
                "for c in cols:\n    out.append((c, df[c].mean()))\n",
                SynKind::ForStatement,
                Some("out.extend(df[cols].mean().items())\n"),
            ),
            (
                "x = {c: df[c].mean() for c in cols}\n",
                SynKind::DictionaryComprehension,
                Some("x = df[cols].mean().to_dict()\n"),
            ),
            (
                "x = [df[c].mean() for c in ('a', 'b')]\n",
                SynKind::ListComprehension,
                None,
            ),
        ] {
            assert_eq!(
                fixed(source, kind, "", pandas_column_loop).as_deref(),
                result,
                "{source}"
            );
        }
    }

    #[test]
    fn a_melt_keeps_statements_that_share_a_line() {
        let long = "pd.DataFrame({'col': c, 'val': df[c]})";
        let source = format!(
            "def f(df):\n    x = 1; parts = []\n    for c in ['a', 'b']:\n        parts.append({long})\n    return pd.concat(parts, ignore_index=True)\n"
        );
        assert_eq!(
            fixed(
                &source,
                SynKind::ForStatement,
                "",
                pandas_column_loop_to_long
            ),
            None
        );
        let piece = "df[['id', c]].rename(columns={c: 'val'}).assign(col=c)";
        let one_line = format!(
            "def f(df):\n    parts = [{piece} for c in cols]; out = pd.concat(parts)\n    return out\n"
        );
        let own_line = format!(
            "def f(df):\n    parts = [{piece} for c in cols]\n    return pd.concat(parts)\n"
        );
        let run = |source: &str| {
            fixed(
                source,
                SynKind::ListComprehension,
                "[df",
                pandas_column_loop_to_long,
            )
        };
        assert_eq!(run(&one_line), None);
        assert_eq!(
            run(&own_line).as_deref(),
            Some(
                "def f(df):\n    return df.melt(id_vars=['id'], value_vars=cols, var_name=\"col\", value_name=\"val\")\n"
            )
        );
    }

    #[test]
    fn a_growing_frame_is_built_after_its_loop() {
        let source = "for x in xs:\n    out = pd.concat([out, g(x)])  # grow\ny = 1\n";
        assert_eq!(
            fixed(source, SynKind::Assignment, "out", pandas_concat_in_loop).as_deref(),
            Some(
                "frames = [out]\nfor x in xs:\n    frames.append(g(x))  # grow\nout = pd.concat(frames)\ny = 1\n"
            )
        );
        let source = "out = pd.DataFrame(columns=['a'])\nfor i in xs:\n    out.loc[len(out)] = [g(i)]\nrows = 1\n";
        assert_eq!(
            fixed(
                source,
                SynKind::Assignment,
                "out.loc",
                pandas_frame_growth_in_loop
            )
            .as_deref(),
            Some(
                "rows_2 = []\nfor i in xs:\n    rows_2.append([g(i)])\nout = pd.DataFrame(rows_2, columns=['a'])\nrows = 1\n"
            )
        );
    }

    #[test]
    fn column_writes_read_an_earlier_one_with_the_pandas_alias() {
        let source = "import pandas as p\ndf['a'] = df['x'] + 1  # first\ndf['b'] = df['a'] * 2\n";
        assert_eq!(
            fixed(
                source,
                SynKind::ExpressionStatement,
                "df['a']",
                pandas_frame_column_write
            )
            .as_deref(),
            Some(
                "import pandas as p\ndf = df.assign(\n    a=df['x'] + 1,  # first\n    b=p.col('a') * 2,\n)\n"
            )
        );
    }

    #[test]
    fn a_query_keeps_its_meaning_over_lines() {
        for (query, condition) in [
            (
                "'a > 1 and not b'",
                Some("(pd.col(\"a\") > 1) & (~(pd.col(\"b\")))"),
            ),
            ("' a > 1 '", Some("pd.col(\"a\") > 1")),
            (
                "'''\n  a > 1 or\n  b in [1,\n2]\n'''",
                Some("(pd.col(\"a\") > 1) | (pd.col(\"b\").isin([1,\n2]))"),
            ),
            (
                "'''(a > 1\n or b)'''",
                Some("((pd.col(\"a\") > 1) | (pd.col(\"b\")))"),
            ),
            ("'''a > 1\n and b'''", None),
            ("'a > @x'", None),
            ("'a > 1 b'", None),
            ("'a = 1'", None),
            ("''", None),
        ] {
            let source = format!("df.query({query})\n");
            assert_eq!(
                fixed(&source, SynKind::Call, "df", pandas_query_string),
                condition.map(|condition| format!("df.loc[{condition}]\n")),
                "{query}"
            );
        }
    }

    #[test]
    fn a_row_loop_becomes_a_column_expression() {
        for (source, result) in [
            (
                "for r in df.itertuples():\n    t += r.a * r.b\n",
                Some("t += (df[\"a\"] * df[\"b\"]).sum()\n"),
            ),
            (
                "for r in df.to_dict('records'):\n    out.append(r['a'])\n",
                Some("out.extend(df['a'].tolist())\n"),
            ),
            (
                "for i in range(len(df)):\n    out.append(df.iloc[i]['a'] + df['b'].iloc[i])\n",
                Some("out.extend((df['a'] + df['b']).tolist())\n"),
            ),
            ("for i, r in df.iterrows():\n    out.append(r['a'])\n", None),
            ("for r in df.itertuples():\n    out.append(g(r))\n", None),
        ] {
            assert_eq!(
                fixed(source, SynKind::ForStatement, "", pandas_row_loop).as_deref(),
                result,
                "{source}"
            );
        }
        assert_eq!(
            fixed(
                "x = [a + b for a, b in zip(df['a'].values, df['b'])]\n",
                SynKind::Call,
                "zip",
                pandas_zip_over_columns
            )
            .as_deref(),
            Some("x = (df['a'] + df['b']).tolist()\n")
        );
    }

    #[test]
    fn repeated_reset_index_checks_outer_reset_index_args_only() {
        let run = |source: &str| {
            fixed(
                source,
                SynKind::FunctionDefinition,
                "",
                pandas_repeated_reset_index,
            )
        };
        assert_eq!(
            run(
                "def f(df):\n    a = df.reset_index(drop=True).sort_values(\"x\").reset_index()\n    return a.reset_index()\n"
            ),
            None
        );
        assert_eq!(
            run(
                "def f(df):\n    a = df.sort_values(\"x\").reset_index(drop=True)\n    b = a.reset_index()\n    return b.reset_index()\n"
            )
            .as_deref(),
            Some(
                "def f(df):\n    a = df.sort_values(\"x\", ignore_index=True)\n    b = a.reset_index()\n    return b.reset_index()\n"
            )
        );
        assert_eq!(
            run(
                "def f(df):\n    df.sort_values(\"x\").reset_index(drop=True, inplace=True)\n    return df.reset_index().reset_index()\n"
            ),
            None
        );
    }

    #[test]
    fn repeated_reset_index_moves_into_a_groupby_that_only_aggregates() {
        let source = "def f(df):\n    g = df.groupby('k')\n    a = g['x'].sum().reset_index()\n    return a, g.mean().reset_index()\n";
        let run = |source: &str| {
            fixed(
                source,
                SynKind::FunctionDefinition,
                "",
                pandas_repeated_reset_index,
            )
        };
        assert_eq!(
            run(source).as_deref(),
            Some(
                "def f(df):\n    g = df.groupby('k', as_index=False)\n    a = g['x'].sum()\n    return a, g.mean()\n"
            )
        );
        assert_eq!(run(&source.replace("return a", "return g, a")), None);
    }

    #[test]
    fn pickle_hdf_roundtrip_renames_only_path_suffixes() {
        for (source, start, result) in [
            (
                "def f(df):\n    df.to_hdf(\"store.hdf5\", key=\"df\")\n    print(\"store.hdf5\")\n    return pd.read_hdf(\"store.hdf5\", key=\"df\")\n",
                "df.to_hdf",
                Some(
                    "def f(df):\n    df.to_parquet(\"store.parquet\")\n    print(\"store.parquet\")\n    return pd.read_parquet(\"store.parquet\")\n",
                ),
            ),
            (
                "def f(cfg):\n    cfg.pkl.to_pickle(\"dir.pkl/store.pkl\")\n    return pd.read_pickle(\"dir.pkl/store.pkl\")\n",
                "cfg.pkl.to_pickle",
                Some(
                    "def f(cfg):\n    cfg.pkl.to_parquet(\"dir.pkl/store.parquet\")\n    return pd.read_parquet(\"dir.pkl/store.parquet\")\n",
                ),
            ),
            (
                "def f(df, folder):\n    df.to_hdf(folder / \"clean.hdf5\", key=\"k\")\n    return pd.read_hdf(folder / \"clean.hdf5\", key=\"k\")\n",
                "df.to_hdf",
                Some(
                    "def f(df, folder):\n    df.to_parquet(folder / \"clean.parquet\")\n    return pd.read_parquet(folder / \"clean.parquet\")\n",
                ),
            ),
            (
                "def f(df):\n    df.to_hdf(\"a.h5\", key=\"x\")\n    return pd.read_hdf(\"a.h5\", key=\"y\")\n",
                "df.to_hdf",
                None,
            ),
        ] {
            assert_eq!(
                fixed(source, SynKind::Call, start, pandas_pickle_hdf_roundtrip).as_deref(),
                result,
                "{source}"
            );
        }
    }

    #[test]
    fn read_csv_converters_preserves_comments_when_deleting_kwarg() {
        let run = |source: &str| fixed(source, SynKind::Call, "", pandas_read_csv_converters);
        assert_eq!(
            run(
                "pd.read_csv(\n    path,  # raw dump\n    converters={\"name\": str.strip},\n    dtype=str,\n)\n"
            )
            .as_deref(),
            Some(
                "pd.read_csv(\n    path,  # raw dump\n    dtype=str,\n).assign(name=lambda d: d[\"name\"].str.strip())\n"
            )
        );
        assert_eq!(
            run(
                "pd.read_csv(\n    path,\n    dtype=str,  # raw dump\n    converters={\"name\": str.strip},\n)\n"
            ),
            None
        );
        assert_eq!(
            run("pd.read_csv(path, dtype=str, converters={\"name\": str.strip})\n").as_deref(),
            Some("pd.read_csv(path, dtype=str).assign(name=lambda d: d[\"name\"].str.strip())\n")
        );
    }
}
