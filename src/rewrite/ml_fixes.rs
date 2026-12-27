//! Structural Python autofixes for scikit-learn, `XGBoost`, `LightGBM`, CVXPY, `DSPy`, and ML rules.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use super::algebra::replacements;
use super::call_edit::{insert_kwarg, replace_kwarg_value, target_call};
use super::python_edit::{
    block_stmts, call_arg_nodes, callee_leaf, delete_delimited_span, delete_statement_or_pass,
    find_binding_in_scope, find_kw, find_preceding_assign, full_stmt_removal_range,
    has_direct_import, indent_block_text, is_empty_list_init, is_non_var_identifier, leaf_name,
    line_end_after, module_import_alias, non_comment_children, parse_append_call, positional_args,
    prev_stmt, reindent_snippet, split_assign_stmt, split_call_args, subscript_indices,
    substitute_identifier, unpack_target_names, unwrap_chained_call, upsert_kwarg, validate_edits,
    value_refs_in_scope,
};
use super::scope::{
    body_insertion_point, enclosing_def_or_class, fresh_name, indent_of, replace_ranges,
    scope_allows_rewrite,
};
use crate::names::{
    FileIndex, import_binding, is_bound, is_identifier_named, is_parameter_name, statement_around,
};
use crate::syntax::{Node, keyword_arg, python_string_literal, same_node};
use crate::text_edit::Replacement;
use xpd_fix::build::add_parameter;
use xpd_python::SyntaxView;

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

enum ImportPlan {
    Conflict,
    Present,
    Insert(Replacement),
}

fn ensure_from_import(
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

/// Wraps `LinearExplainer`'s masker argument with `shap.maskers.Independent(...)` and drops deprecated kwargs.
pub(super) fn shap_linear_masker(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let args = call.field("arguments")?;
    if args.kind() != "argument_list" {
        return None;
    }
    let items = non_comment_children(&args);
    let delete_indices: Vec<usize> = items
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            if item.kind() != "keyword_argument" {
                return None;
            }
            let name = item.field("name")?;
            matches!(
                name.text().as_ref(),
                "feature_dependence" | "feature_perturbation"
            )
            .then_some(idx)
        })
        .collect();
    if delete_indices.is_empty() {
        return None;
    }
    let mut edits = Vec::new();
    let pos = positional_args(&items);
    let has_list_splat = items.iter().any(|item| item.kind() == "list_splat");
    let masker = keyword_arg(&call, "masker").or_else(|| {
        if has_list_splat {
            None
        } else {
            pos.get(1).copied().cloned()
        }
    })?;
    if !masker.text().contains("maskers.") {
        edits.push(Replacement {
            range: masker.range(),
            text: format!("shap.maskers.Independent({})", masker.text()),
        });
    }
    let mut run = 0;
    while run < delete_indices.len() {
        let first = delete_indices[run];
        let mut last = first;
        while run + 1 < delete_indices.len() && delete_indices[run + 1] == last + 1 {
            run += 1;
            last = delete_indices[run];
        }
        edits.push(delete_delimited_span(&args, &items, first, last, source)?);
        run += 1;
    }
    validate_edits(edits)
}

/// Replaces non-positive `low` bounds in `skrub.choose_float` (`1e-4`) and `choose_int` (`1`).
pub(super) fn skrub_choose_log_low(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let replacement = match callee_leaf(&call)?.as_str() {
        "choose_float" => "1e-4",
        "choose_int" => "1",
        _ => return None,
    };
    if keyword_arg(&call, "low").is_some() {
        return validate_edits(vec![replace_kwarg_value(&call, "low", replacement)?]);
    }
    let args = call.field("arguments")?;
    let items = non_comment_children(&args);
    let first = positional_args(&items).first().copied()?;
    if first.text() == replacement {
        return None;
    }
    validate_edits(vec![Replacement {
        range: first.range(),
        text: replacement.to_owned(),
    }])
}

/// Returns whether `leaf` names a `tslearn` scaler affected by `per_timeseries`.
fn is_tslearn_scaler(leaf: &str) -> bool {
    matches!(
        leaf,
        "TimeSeriesScalerMinMax" | "TimeSeriesScalerMeanVariance"
    )
}

/// Sets `per_timeseries=False` on a chained or previously bound `tslearn` scaler constructor.
pub(super) fn tslearn_per_timeseries(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    if callee_leaf(&call).is_some_and(|leaf| is_tslearn_scaler(&leaf)) {
        return validate_edits(vec![upsert_kwarg(
            &call,
            source,
            "per_timeseries",
            "False",
        )?]);
    }
    let func = call.field("function")?;
    if func.kind() != "attribute" || func.field("attribute")?.text() != "inverse_transform" {
        return None;
    }
    let obj = func.field("object")?;
    let ctor = if obj.kind() == "call" {
        unwrap_chained_call(&obj, is_tslearn_scaler)?
    } else if obj.kind() == "identifier" {
        let stmt = statement_around(call.clone())?;
        let (_, assign) = find_binding_in_scope(&stmt, &obj.text())?;
        let rhs = assign.field("right")?;
        unwrap_chained_call(&rhs, is_tslearn_scaler)?
    } else {
        return None;
    };
    let ctor_args = ctor.field("arguments")?;
    if ctor_args
        .named_children()
        .any(|arg| matches!(arg.kind().as_ref(), "list_splat" | "dictionary_splat"))
    {
        return None;
    }
    validate_edits(vec![upsert_kwarg(
        &ctor,
        source,
        "per_timeseries",
        "False",
    )?])
}

/// Maps a known invertible transform function node to its inverse expression string.
fn known_inverse_expr(func: &Node<'_>, index: &FileIndex<'_>) -> Option<String> {
    let (prefix, leaf) = match func.kind().as_ref() {
        "attribute" => {
            let obj = func.field("object")?.text().into_owned();
            let attr = func.field("attribute")?.text().into_owned();
            (Some(obj), attr)
        }
        "identifier" => (None, func.text().into_owned()),
        _ => return None,
    };
    let inverse = match leaf.as_str() {
        "log1p" => "expm1",
        "log" => "exp",
        "log2" => "exp2",
        "arcsinh" => "sinh",
        "sqrt" => "square",
        _ => return None,
    };
    match prefix.as_deref() {
        Some(pkg @ ("np" | "numpy")) => Some(format!("{pkg}.{inverse}")),
        Some("math") if matches!(inverse, "expm1" | "exp" | "exp2") => {
            Some(format!("math.{inverse}"))
        }
        None => {
            let imported = index
                .occurrences(inverse)
                .iter()
                .any(|occ| import_binding(occ).is_some());
            imported.then(|| inverse.to_owned())
        }
        _ => None,
    }
}

/// Adds `inverse_func=` to `FunctionTransformer` inside `GlobalSklearnTransformer` for known bijections.
pub(super) fn mlforecast_known_inverse(
    matched: &Node<'_>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let outer = target_call(matched)?;
    let outer_args = outer.field("arguments")?;
    let outer_items = non_comment_children(&outer_args);
    let fn_call = keyword_arg(&outer, "transformer")
        .or_else(|| positional_args(&outer_items).first().copied().cloned())?;
    if fn_call.kind() != "call" || callee_leaf(&fn_call).as_deref() != Some("FunctionTransformer") {
        return None;
    }
    let fn_args = fn_call.field("arguments")?;
    let fn_items = non_comment_children(&fn_args);
    if fn_items
        .iter()
        .any(|item| matches!(item.kind().as_ref(), "list_splat" | "dictionary_splat"))
    {
        return None;
    }
    let pos = positional_args(&fn_items);
    let func_expr = keyword_arg(&fn_call, "func").or_else(|| pos.first().copied().cloned())?;
    let inverse = known_inverse_expr(&func_expr, index)?;
    if keyword_arg(&fn_call, "inverse_func").is_some() {
        return validate_edits(vec![replace_kwarg_value(
            &fn_call,
            "inverse_func",
            &inverse,
        )?]);
    }
    if let Some(pos_inv) = pos.get(1).copied()
        && pos_inv.kind() == "none"
    {
        return validate_edits(vec![Replacement {
            range: pos_inv.range(),
            text: inverse,
        }]);
    }
    validate_edits(vec![insert_kwarg(
        &fn_call,
        source,
        "inverse_func",
        &inverse,
    )?])
}

/// Resolves the `context` callee matching a `dspy.configure` or bare `configure` call.
fn resolve_dspy_context_callee(func: &Node<'_>, index: &FileIndex<'_>) -> Option<String> {
    match func.kind().as_ref() {
        "attribute" => Some(format!("{}.context", func.field("object")?.text())),
        "identifier" => {
            let has_context = index
                .occurrences("context")
                .iter()
                .any(|occ| import_binding(occ).is_some());
            if has_context {
                Some("context".to_owned())
            } else if index
                .occurrences("dspy")
                .iter()
                .any(|occ| import_binding(occ).is_some())
            {
                Some("dspy.context".to_owned())
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Rewrites `dspy.configure(...)` inside `forward()` to `with dspy.context(...):` and indents siblings.
pub(super) fn dspy_configure_to_context(
    matched: &Node<'_>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let stmt = call.parent()?;
    if stmt.kind() != "expression_statement" || non_comment_children(&stmt).len() != 1 {
        return None;
    }
    let block = stmt.parent()?;
    if block.kind() != "block" || !stmt.next_all().any(|sibling| sibling.kind() != "comment") {
        return None;
    }
    let ctx_callee = resolve_dspy_context_callee(&call.field("function")?, index)?;
    let args = call.field("arguments")?;
    let indent = indent_of(source, &stmt)?;
    let step = block
        .parent()
        .and_then(|owner| indent_of(source, &owner))
        .and_then(|parent_indent| indent.strip_prefix(parent_indent))
        .filter(|diff| !diff.is_empty())
        .unwrap_or("    ");
    let stmt_end = stmt.range().end;
    let newline_rel = source[stmt_end..].find('\n')?;
    let tail = &source[stmt_end..stmt_end + newline_rel];
    if !tail.trim().is_empty() && !tail.trim_start().starts_with('#') {
        return None;
    }
    let after_newline = stmt_end + newline_rel + 1;
    let block_end = block.range().end;
    if block_end <= after_newline {
        return None;
    }
    if block.dfs().any(|n| {
        n.range().start >= after_newline && n.kind() == "string" && n.text().contains('\n')
    }) {
        return None;
    }
    let mut rendered = format!("with {ctx_callee}{}:{tail}", args.text());
    for line in source[after_newline..block_end].split('\n') {
        rendered.push('\n');
        if !line.trim().is_empty() {
            rendered.push_str(step);
            rendered.push_str(line);
        }
    }
    validate_edits(vec![Replacement {
        range: stmt.range().start..block_end,
        text: rendered,
    }])
}

/// Returns whether `leaf` names an `interpret` EBM estimator.
fn is_ebm_ctor(leaf: &str) -> bool {
    matches!(
        leaf,
        "ExplainableBoostingClassifier" | "ExplainableBoostingRegressor"
    )
}

/// Sets `interactions=0` on the `ExplainableBoosting*` constructor bound to `obj.monotonize(...)`.
pub(super) fn ebm_zero_interactions(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let func = call.field("function")?;
    if func.kind() != "attribute" || func.field("attribute")?.text() != "monotonize" {
        return None;
    }
    let obj = func.field("object")?;
    if obj.kind() != "identifier" {
        return None;
    }
    let stmt = statement_around(call.clone())?;
    let (_, assign) = find_binding_in_scope(&stmt, &obj.text())?;
    let rhs = assign.field("right")?;
    let ctor = unwrap_chained_call(&rhs, is_ebm_ctor)?;
    validate_edits(vec![upsert_kwarg(&ctor, source, "interactions", "0")?])
}

/// Checks whether `other_stmt` is an assignment to `m.predict_interval(x, ...)` or `m.predict_set(x, ...)`.
fn match_interval_assignment<'t>(
    other_stmt: &Node<'t>,
    model_name: &str,
    x_text: &str,
) -> Option<Node<'t>> {
    if other_stmt.kind() != "expression_statement" {
        return None;
    }
    let assign = other_stmt.named_children().next()?;
    if assign.kind() != "assignment" {
        return None;
    }
    let rhs = assign.field("right")?;
    if rhs.kind() != "call" {
        return None;
    }
    let func = rhs.field("function")?;
    if func.kind() != "attribute"
        || !matches!(
            func.field("attribute")?.text().as_ref(),
            "predict_interval" | "predict_set"
        )
        || func.field("object")?.text() != model_name
    {
        return None;
    }
    let args = rhs.field("arguments")?;
    let items = non_comment_children(&args);
    let first_arg = positional_args(&items).first().copied()?;
    (first_arg.text() == x_text).then_some(assign)
}

/// Returns whether statements strictly between `first` and `second` stay free of `names`.
fn interval_free_of(first: &Node<'_>, second: &Node<'_>, names: &[&str]) -> bool {
    let (start, end) = if first.range().end <= second.range().start {
        (first.range().end, second.range().start)
    } else {
        (second.range().end, first.range().start)
    };
    let Some(block) = first.parent() else {
        return false;
    };
    for child in block.named_children() {
        if child.kind() == "comment" || child.range().start < start || child.range().end > end {
            continue;
        }
        if child
            .dfs()
            .any(|node| node.kind() == "identifier" && names.contains(&node.text().as_ref()))
        {
            return false;
        }
    }
    true
}

/// Builds the LHS rewrite on the paired `predict_interval`/`predict_set` assignment to bind `y_pred`.
fn rewrite_interval_lhs(
    other_left: &Node<'_>,
    other_stmt: &Node<'_>,
    y_pred: String,
    edits: &mut Vec<Replacement>,
) -> Option<()> {
    if matches!(other_left.kind().as_ref(), "pattern_list" | "tuple_pattern") {
        let targets = non_comment_children(other_left);
        let [first_target, _] = targets.as_slice() else {
            return None;
        };
        if first_target.text() == "_" {
            edits.push(Replacement {
                range: first_target.range(),
                text: y_pred,
            });
            return Some(());
        }
        return (first_target.text() == y_pred).then_some(());
    }
    if other_left.kind() != "identifier" || other_left.text() == "_" {
        return None;
    }
    let other_name = other_left.text().into_owned();
    let scope = enclosing_def_or_class(other_stmt).unwrap_or_else(|| other_stmt.root().root());
    let is_subscripted = scope.dfs().any(|node| {
        node.kind() == "subscript"
            && node
                .field("value")
                .is_some_and(|v| is_identifier_named(&v, &other_name))
    });
    if is_subscripted {
        return None;
    }
    edits.push(Replacement {
        range: other_left.range(),
        text: format!("{y_pred}, {other_name}"),
    });
    Some(())
}

/// Collapses paired `m.predict(X)` and `m.predict_interval(X)`/`predict_set(X)` into one call.
pub(super) fn mapie_collapse_predict_interval(
    matched: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let pred_call = target_call(matched)?;
    let pred_func = pred_call.field("function")?;
    if pred_func.kind() != "attribute" || pred_func.field("attribute")?.text() != "predict" {
        return None;
    }
    let model_text = pred_func.field("object")?.text().into_owned();
    let pred_args = non_comment_children(&pred_call.field("arguments")?);
    let [x_arg] = pred_args.as_slice() else {
        return None;
    };
    if matches!(
        x_arg.kind().as_ref(),
        "keyword_argument" | "list_splat" | "dictionary_splat"
    ) {
        return None;
    }
    let x_text = x_arg.text().into_owned();
    let pred_stmt = statement_around(pred_call.clone())?;
    if pred_stmt.kind() != "expression_statement" {
        return None;
    }
    let pred_assign = pred_stmt.named_children().next()?;
    if pred_assign.kind() != "assignment"
        || pred_assign
            .field("right")
            .is_none_or(|rhs| rhs.range() != pred_call.range())
    {
        return None;
    }
    let y_pred_node = pred_assign.field("left")?;
    if y_pred_node.kind() != "identifier" {
        return None;
    }
    let y_pred = y_pred_node.text().into_owned();
    let (other_stmt, other_assign) =
        pred_stmt
            .next_all()
            .chain(pred_stmt.prev_all())
            .find_map(|sib| {
                Some((
                    sib.clone(),
                    match_interval_assignment(&sib, &model_text, &x_text)?,
                ))
            })?;
    let adjacent = pred_stmt
        .next_all()
        .find(|n| n.kind() != "comment")
        .is_some_and(|n| n.range() == other_stmt.range())
        || pred_stmt
            .prev_all()
            .find(|n| n.kind() != "comment")
            .is_some_and(|n| n.range() == other_stmt.range());
    if !adjacent
        && (x_arg.kind() != "identifier"
            || !interval_free_of(&pred_stmt, &other_stmt, &[&y_pred, &model_text, &x_text]))
    {
        return None;
    }
    let mut edits = vec![delete_statement_or_pass(&pred_stmt, source)?];
    rewrite_interval_lhs(
        &other_assign.field("left")?,
        &other_stmt,
        y_pred,
        &mut edits,
    )?;
    validate_edits(edits)
}

/// Adds `seed=0` to unseeded `pymoo.optimize.minimize(...)` calls (removing
/// `np.random.seed(...)`) or rewrites global `np.random.<fn>` calls inside `_do(...)` to use
/// `random_state`.
pub(super) fn pymoo_seed_minimize(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let func = call.field("function")?;
    let func_text = func.text();
    if func_text.ends_with(".random.seed") {
        return pymoo_seed_minimize_doc1(&call, source);
    }
    pymoo_operator_random_state(&call, &func, source)
}

fn pymoo_seed_minimize_doc1(seed_call: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    let seed_stmt = seed_call.parent()?;
    if seed_stmt.kind() != "expression_statement" || non_comment_children(&seed_stmt).len() != 1 {
        return None;
    }
    let scope = enclosing_def_or_class(&seed_stmt).unwrap_or_else(|| seed_stmt.root().root());
    let mut edits = Vec::new();
    for node in scope.dfs() {
        if node.kind() != "call" || callee_leaf(&node).as_deref() != Some("minimize") {
            continue;
        }
        if node.field("function")?.kind() != "identifier" {
            return None;
        }
        let Some(args) = node.field("arguments") else {
            continue;
        };
        let items = non_comment_children(&args);
        let skip = items.iter().any(|item| {
            matches!(item.kind().as_ref(), "list_splat" | "dictionary_splat")
                || item.kind() == "keyword_argument"
                    && item.field("name").is_some_and(|n| {
                        matches!(n.text().as_ref(), "seed" | "random_state" | "random_seed")
                    })
        });
        if skip {
            continue;
        }
        edits.push(insert_kwarg(&node, source, "seed", "0")?);
    }
    if edits.is_empty() {
        return None;
    }
    edits.push(delete_statement_or_pass(&seed_stmt, source)?);
    validate_edits(edits)
}

fn pymoo_operator_random_state(
    call: &Node<'_>,
    func: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    if func.kind() != "attribute" {
        return None;
    }
    let obj = func.field("object")?;
    if !matches!(obj.text().as_ref(), "np.random" | "numpy.random") {
        return None;
    }
    let do_fn = call.ancestors().find(|anc| {
        anc.kind() == "function_definition" && anc.field("name").is_some_and(|n| n.text() == "_do")
    })?;
    let params = do_fn.field("parameters")?;
    let mut edits = vec![Replacement {
        range: obj.range(),
        text: "random_state".to_owned(),
    }];
    let has_rs = params
        .dfs()
        .any(|n| n.kind() == "identifier" && n.text() == "random_state");
    if !has_rs {
        let view = SyntaxView::parse(source);
        let function = same_node(view.root(source), &do_fn)?;
        let parameter = add_parameter(function, "random_state=None")?;
        edits.extend(replacements(&[parameter]));
    }
    validate_edits(edits)
}

/// Returns whether `leaf` names a linear estimator paired with `MonotonicSplineTransformer`.
fn is_sklego_linear_estimator(leaf: &str) -> bool {
    matches!(
        leaf,
        "LinearRegression"
            | "Ridge"
            | "Lasso"
            | "LassoCV"
            | "ElasticNet"
            | "ElasticNetCV"
            | "LADRegression"
            | "QuantileRegression"
            | "ImbalancedLinearRegression"
    )
}

/// Sets `positive=True` on the downstream linear estimator in a `MonotonicSplineTransformer` pipeline.
pub(super) fn sklego_spline_positive(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    let spline_call = target_call(matched)?;
    let pipeline_call = spline_call.ancestors().find(|ancestor| {
        ancestor.kind() == "call"
            && callee_leaf(ancestor).is_some_and(|leaf| {
                matches!(
                    leaf.as_str(),
                    "Pipeline" | "make_pipeline" | "DebugPipeline" | "make_debug_pipeline"
                )
            })
    })?;
    let args = pipeline_call.field("arguments")?;
    let mut edits = Vec::new();
    for node in args.dfs() {
        if node.kind() != "call" || node.range().start <= spline_call.range().end {
            continue;
        }
        if !callee_leaf(&node).is_some_and(|leaf| is_sklego_linear_estimator(&leaf)) {
            continue;
        }
        if keyword_arg(&node, "positive").is_some_and(|v| v.text() == "True") {
            continue;
        }
        edits.push(upsert_kwarg(&node, source, "positive", "True")?);
    }
    validate_edits(edits)
}

/// Increments an odd integer literal `n_components` by 1 in `skrub.MinHashEncoder`.
pub(super) fn skrub_even_minhash_components(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let val = keyword_arg(&call, "n_components")?;
    if val.kind() != "integer" {
        return None;
    }
    let clean: String = val.text().chars().filter(|&ch| ch != '_').collect();
    let count: u64 = clean.parse().ok()?;
    if count.is_multiple_of(2) {
        return None;
    }
    let even = count.checked_add(1)?;
    validate_edits(vec![replace_kwarg_value(
        &call,
        "n_components",
        &even.to_string(),
    )?])
}

/// Returns whether `leaf` names an `XGBoost` quantile matrix constructor.
fn is_quantile_dmatrix(leaf: &str) -> bool {
    matches!(leaf, "QuantileDMatrix" | "ExtMemQuantileDMatrix")
}

/// Inserts or updates `ref=<dtrain>` on an evaluation `QuantileDMatrix` call.
pub(super) fn xgboost_quantile_ref(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    if matched.kind() == "tuple" {
        let train_call = matched.ancestors().find(|ancestor| {
            ancestor.kind() == "call" && callee_leaf(ancestor).as_deref() == Some("train")
        })?;
        let train_args = train_call.field("arguments")?;
        let train_items = non_comment_children(&train_args);
        let dtrain = keyword_arg(&train_call, "dtrain")
            .or_else(|| positional_args(&train_items).get(1).copied().cloned())?;
        if dtrain.kind() != "identifier" {
            return None;
        }
        let dtrain_name = dtrain.text().into_owned();
        let eval_expr = non_comment_children(matched).into_iter().next()?;
        let qdm_call = if eval_expr.kind() == "call"
            && callee_leaf(&eval_expr).is_some_and(|leaf| is_quantile_dmatrix(&leaf))
        {
            eval_expr
        } else if eval_expr.kind() == "identifier" {
            let train_stmt = statement_around(train_call.clone())?;
            let (eval_stmt, eval_assign) = find_binding_in_scope(&train_stmt, &eval_expr.text())?;
            if let Some((dtrain_stmt, _)) = find_binding_in_scope(&train_stmt, &dtrain_name)
                && dtrain_stmt.range().start > eval_stmt.range().start
            {
                return None;
            }
            let rhs = eval_assign.field("right")?;
            if rhs.kind() != "call"
                || !callee_leaf(&rhs).is_some_and(|leaf| is_quantile_dmatrix(&leaf))
            {
                return None;
            }
            rhs
        } else {
            return None;
        };
        return validate_edits(vec![upsert_kwarg(&qdm_call, source, "ref", &dtrain_name)?]);
    }
    let eval_call = target_call(matched)?;
    if !callee_leaf(&eval_call).is_some_and(|leaf| is_quantile_dmatrix(&leaf)) {
        return None;
    }
    let stmt = statement_around(eval_call.clone())?;
    let train_name = stmt.prev_all().find_map(|earlier| {
        if earlier.kind() != "expression_statement" {
            return None;
        }
        let assign = earlier.named_children().next()?;
        if assign.kind() != "assignment" {
            return None;
        }
        let (left, rhs) = (assign.field("left")?, assign.field("right")?);
        (left.kind() == "identifier"
            && rhs.kind() == "call"
            && callee_leaf(&rhs)
                .is_some_and(|leaf| is_quantile_dmatrix(&leaf) || leaf == "DMatrix"))
        .then(|| left.text().into_owned())
    })?;
    validate_edits(vec![upsert_kwarg(&eval_call, source, "ref", &train_name)?])
}

/// Moves an `EarlyStopping(...)` binding from before a `for` loop to the top of its body.
pub(super) fn xgboost_fresh_early_stopping(
    matched: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    if matched.kind() != "identifier" {
        return None;
    }
    let cb_name = matched.text().into_owned();
    let for_stmt = matched
        .ancestors()
        .take_while(|ancestor| {
            !matches!(
                ancestor.kind().as_ref(),
                "function_definition" | "class_definition" | "lambda"
            )
        })
        .find(|ancestor| ancestor.kind() == "for_statement")?;
    let (cb_stmt, cb_assign) = find_binding_in_scope(&for_stmt, &cb_name)?;
    if cb_stmt.parent()?.range() != for_stmt.parent()?.range() {
        return None;
    }
    let rhs = cb_assign.field("right")?;
    if rhs.kind() != "call" || callee_leaf(&rhs).as_deref() != Some("EarlyStopping") {
        return None;
    }
    let scope = enclosing_def_or_class(&for_stmt).unwrap_or_else(|| for_stmt.root().root());
    let cb_range = cb_stmt.range();
    let for_range = for_stmt.range();
    let used_outside_loop = scope.dfs().any(|node| {
        if !is_identifier_named(&node, &cb_name) || is_non_var_identifier(&node) {
            return false;
        }
        let range = node.range();
        let in_cb = range.start >= cb_range.start && range.end <= cb_range.end;
        let in_for = range.start >= for_range.start && range.end <= for_range.end;
        !in_cb && !in_for
    });
    if used_outside_loop {
        return None;
    }
    let body = for_stmt.field("body")?;
    let first_body_stmt = body
        .named_children()
        .find(|child| child.kind() != "comment")?;
    let cb_indent = indent_of(source, &cb_stmt)?;
    let body_indent = indent_of(source, &first_body_stmt)?;
    let moved_stmt = reindent_snippet(&cb_stmt.text(), cb_indent, body_indent);
    let insert_at = first_body_stmt.range().start;
    validate_edits(vec![
        delete_statement_or_pass(&cb_stmt, source)?,
        Replacement {
            range: insert_at..insert_at,
            text: format!("{moved_stmt}\n{body_indent}"),
        },
    ])
}

/// Rewrites `category_encoders` encoders shipped in scikit-learn to `make_column_transformer`.
pub(super) fn sklearn_ships_encoder(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let cls = leaf_name(&call.field("function")?)?;
    let sklearn_ctor = match cls.as_str() {
        "OneHotEncoder" => {
            "sklearn.preprocessing.OneHotEncoder(handle_unknown=\"ignore\", sparse_output=False)"
        }
        "OrdinalEncoder" => {
            "sklearn.preprocessing.OrdinalEncoder(handle_unknown=\"use_encoded_value\", unknown_value=-1)"
        }
        "TargetEncoder" => "sklearn.preprocessing.TargetEncoder()",
        _ => return None,
    };
    let (pos, kwargs) = split_call_args(&call)?;
    if !pos.is_empty() {
        return None;
    }
    let mut target_cols: Option<String> = None;
    let mut return_df_false = false;
    for (name, val) in kwargs {
        match name.as_str() {
            "cols" => target_cols = Some(val.text().into_owned()),
            "return_df" if val.kind() == "false" => return_df_false = true,
            "return_df" | "verbose" | "use_cat_names" => {}
            _ => return None,
        }
    }
    let cols_expr = target_cols.unwrap_or_else(|| {
        "sklearn.compose.make_column_selector(dtype_include=[\"object\", \"category\"])".to_owned()
    });
    let suffix = if return_df_false {
        ""
    } else {
        ".set_output(transform=\"pandas\")"
    };
    Some(vec![Replacement {
        range: call.range(),
        text: format!(
            "make_column_transformer(({sklearn_ctor}, {cols_expr}), remainder=\"passthrough\"){suffix}"
        ),
    }])
}

/// Parsed pre-split transform or fit operation.
struct PreSplitOp<'t> {
    stmt: Node<'t>,
    target_var: Option<String>,
    target_cols: Option<String>,
    resample_y_var: Option<String>,
    encoder_expr: Node<'t>,
    x_expr: Node<'t>,
    y_expr: Option<Node<'t>>,
    kind: PreSplitKind,
}

/// Category of pre-split leakage operation.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PreSplitKind {
    Transform,
    FitOnly,
    Resample,
}

/// Shared leakage rewriter moving `fit`, `fit_transform`, or `fit_resample` after `train_test_split`.
pub(super) fn encode_before_split(
    matched: &Node<'_>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    if matched.kind() == "call"
        && matched
            .field("function")
            .and_then(|f| leaf_name(&f))
            .is_some_and(|n| n == "train_test_split")
    {
        return encode_before_split_from_split_call(matched, source, index);
    }
    let op = parse_pre_split_op(matched)?;
    let scope = enclosing_def_or_class(&op.stmt).unwrap_or_else(|| op.stmt.root().root());
    scope_allows_rewrite(&scope)?;
    let (split_stmt, split_call) = find_following_split(&op)?;
    if op.target_cols.is_some() {
        let frame = op.target_var.as_deref()?;
        if op.y_expr.as_ref().is_some_and(|y| {
            y.kind() != "subscript" || y.field("value").is_none_or(|v| v.text() != frame)
        }) || op
            .stmt
            .next_all()
            .take_while(|stmt| stmt.range() != split_stmt.range())
            .any(|stmt| !value_refs_in_scope(&stmt, frame).is_empty())
        {
            return None;
        }
    }
    if let Some(ref var) = op.target_var
        && op.target_cols.is_none()
        && value_refs_in_scope(&scope, var).len() != 2
    {
        return None;
    }
    if let Some(ref y_var) = op.resample_y_var
        && value_refs_in_scope(&scope, y_var).len() != 2
    {
        return None;
    }
    build_post_split_edits(&op, &split_stmt, &split_call, source, index)
}

/// Handles `skfolio/skfolio-preselection-before-split` Doc 1 where `train_test_split` is matched.
fn encode_before_split_from_split_call(
    split_call: &Node<'_>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let split_stmt = statement_around(split_call.clone())?;
    let (pos, _) = split_call_args(split_call)?;
    let first_arg = pos.first()?;
    if first_arg.kind() != "identifier" {
        return None;
    }
    let var = first_arg.text().into_owned();
    let (assign_stmt, rhs) = find_preceding_assign(&split_stmt, &var)?;
    let scope = enclosing_def_or_class(&split_stmt).unwrap_or_else(|| split_stmt.root().root());
    scope_allows_rewrite(&scope)?;
    if value_refs_in_scope(&scope, &var).len() != 2 {
        return None;
    }
    let (encoder_expr, x_expr, y_expr) = parse_fit_transform_call(&rhs)?;
    let op = PreSplitOp {
        stmt: assign_stmt,
        target_var: Some(var),
        target_cols: None,
        resample_y_var: None,
        encoder_expr,
        x_expr,
        y_expr,
        kind: PreSplitKind::Transform,
    };
    build_post_split_edits(&op, &split_stmt, split_call, source, index)
}

/// Parses an assignment or call representing a pre-split fit, `fit_transform`, or `fit_resample`.
fn parse_pre_split_op<'t>(matched: &Node<'t>) -> Option<PreSplitOp<'t>> {
    let stmt = statement_around(matched.clone())?;
    if let Some((left, right)) = split_assign_stmt(&stmt) {
        if let Some((encoder_expr, x_expr, y_expr)) = parse_fit_transform_call(&right) {
            if left.kind() == "identifier" {
                return Some(PreSplitOp {
                    stmt,
                    target_var: Some(left.text().into_owned()),
                    target_cols: None,
                    resample_y_var: None,
                    encoder_expr,
                    x_expr,
                    y_expr,
                    kind: PreSplitKind::Transform,
                });
            }
            if left.kind() == "subscript" {
                let obj = left.field("value")?;
                let cols = subscript_indices(&left);
                if obj.kind() == "identifier" && cols.len() == 1 {
                    return Some(PreSplitOp {
                        stmt,
                        target_var: Some(obj.text().into_owned()),
                        target_cols: Some(cols[0].text().into_owned()),
                        resample_y_var: None,
                        encoder_expr,
                        x_expr,
                        y_expr,
                        kind: PreSplitKind::Transform,
                    });
                }
            }
        }
        if let Some((encoder_expr, x_expr, y_expr)) = parse_fit_resample_call(&right)
            && let Some(names) = unpack_target_names(&left)
            && names.len() == 2
        {
            return Some(PreSplitOp {
                stmt,
                target_var: Some(names[0].clone()),
                target_cols: None,
                resample_y_var: Some(names[1].clone()),
                encoder_expr,
                x_expr,
                y_expr: Some(y_expr),
                kind: PreSplitKind::Resample,
            });
        }
        return None;
    }
    let call = target_call(matched)?;
    let (encoder_expr, x_expr, y_expr) = parse_fit_call(&call)?;
    Some(PreSplitOp {
        stmt,
        target_var: None,
        target_cols: None,
        resample_y_var: None,
        encoder_expr,
        x_expr,
        y_expr,
        kind: PreSplitKind::FitOnly,
    })
}

/// Parses `enc.fit_transform(X[, y])` or `enc.fit(X[, y]).transform(X)`.
fn parse_fit_transform_call<'t>(node: &Node<'t>) -> Option<(Node<'t>, Node<'t>, Option<Node<'t>>)> {
    if node.kind() != "call" {
        return None;
    }
    let func = node.field("function")?;
    if func.kind() != "attribute" {
        return None;
    }
    let attr = func.field("attribute")?.text();
    if attr == "fit_transform" {
        let (pos, kwargs) = split_call_args(node)?;
        if !kwargs.is_empty() || pos.is_empty() || pos.len() > 2 {
            return None;
        }
        return Some((func.field("object")?, pos[0].clone(), pos.get(1).cloned()));
    }
    if attr == "transform" {
        let fit_call = func.field("object")?;
        let (enc, x_fit, y_fit) = parse_fit_call(&fit_call)?;
        let (pos, kwargs) = split_call_args(node)?;
        if !kwargs.is_empty() || pos.len() != 1 || pos[0].text() != x_fit.text() {
            return None;
        }
        return Some((enc, x_fit, y_fit));
    }
    None
}

/// Parses `enc.fit(X[, y])`.
fn parse_fit_call<'t>(node: &Node<'t>) -> Option<(Node<'t>, Node<'t>, Option<Node<'t>>)> {
    if node.kind() != "call" {
        return None;
    }
    let func = node.field("function")?;
    if func.kind() != "attribute" || func.field("attribute")?.text() != "fit" {
        return None;
    }
    let (pos, kwargs) = split_call_args(node)?;
    if !kwargs.is_empty() || pos.is_empty() || pos.len() > 2 {
        return None;
    }
    Some((func.field("object")?, pos[0].clone(), pos.get(1).cloned()))
}

/// Parses `sampler.fit_resample(X, y)`.
fn parse_fit_resample_call<'t>(node: &Node<'t>) -> Option<(Node<'t>, Node<'t>, Node<'t>)> {
    if node.kind() != "call" {
        return None;
    }
    let func = node.field("function")?;
    if func.kind() != "attribute" || func.field("attribute")?.text() != "fit_resample" {
        return None;
    }
    let (pos, kwargs) = split_call_args(node)?;
    if !kwargs.is_empty() || pos.len() != 2 {
        return None;
    }
    Some((func.field("object")?, pos[0].clone(), pos[1].clone()))
}

/// Locates the following `train_test_split(...)` statement consuming `op`.
fn find_following_split<'t>(op: &PreSplitOp<'t>) -> Option<(Node<'t>, Node<'t>)> {
    let needle = op
        .target_var
        .as_deref()
        .map_or_else(|| op.x_expr.text().into_owned(), ToOwned::to_owned);
    for next in op.stmt.next_all() {
        let found_call = next.dfs().find(|call| {
            call.kind() == "call"
                && call
                    .field("function")
                    .and_then(|f| leaf_name(&f))
                    .is_some_and(|name| name == "train_test_split")
                && split_call_args(call)
                    .is_some_and(|(pos, _)| pos.iter().any(|arg| arg.text() == needle))
        });
        if let Some(call) = found_call {
            return Some((next, call));
        }
    }
    None
}

/// Target `train_test_split` statement context for post-split rewriting.
struct SplitTarget<'a, 'n> {
    stmt: &'a Node<'n>,
    call: &'a Node<'n>,
    updated_split: String,
    n_arrays: usize,
    indent: &'a str,
}

/// Builds replacements moving `op` after `split_stmt` and updating `split_call` inputs.
fn build_post_split_edits<'n>(
    op: &PreSplitOp<'_>,
    split_stmt: &Node<'n>,
    split_call: &Node<'n>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let indent = indent_of(source, split_stmt)?;
    let (pos, _) = split_call_args(split_call)?;
    let n_arrays = pos.len();
    if n_arrays == 0 || n_arrays > 2 {
        return None;
    }
    let mut split_arg_edits = Vec::new();
    if let Some(ref var) = op.target_var
        && op.target_cols.is_none()
        && let Some(arg) = pos.iter().find(|a| a.text() == *var)
    {
        split_arg_edits.push((arg.range(), op.x_expr.text().into_owned()));
    }
    if let Some(ref y_var) = op.resample_y_var
        && let Some(ref y_expr) = op.y_expr
        && let Some(arg) = pos.iter().find(|a| a.text() == *y_var)
    {
        split_arg_edits.push((arg.range(), y_expr.text().into_owned()));
    }
    split_arg_edits.sort_by_key(|(r, _)| r.start);
    let updated_split = replace_ranges(source, split_call.range(), &split_arg_edits);
    let mut edits = vec![Replacement {
        range: full_stmt_removal_range(source, &op.stmt)?,
        text: String::new(),
    }];
    if let Some((left, right)) = split_assign_stmt(split_stmt)
        && right.range() == split_call.range()
    {
        let names = unpack_target_names(&left)?;
        if names.len() != n_arrays * 2 {
            return None;
        }
        let x_needle = op
            .target_var
            .as_deref()
            .map_or_else(|| op.x_expr.text().into_owned(), ToOwned::to_owned);
        let x_idx = pos.iter().position(|a| a.text() == x_needle)?;
        let (x_train, x_test) = (names[x_idx * 2].as_str(), names[x_idx * 2 + 1].as_str());
        let y_train = (n_arrays == 2).then(|| names[(1 - x_idx) * 2].as_str());
        let post_lines = build_post_split_lines(op, x_train, x_test, y_train, source, index)?;
        for (range, text) in split_arg_edits {
            edits.push(Replacement { range, text });
        }
        let insert_at = line_end_after(split_stmt, source)?;
        let mut joined = String::new();
        for line in post_lines {
            let _ = write!(joined, "\n{indent}{line}");
        }
        edits.push(Replacement {
            range: insert_at..insert_at,
            text: joined,
        });
        return Some(edits);
    }
    let target = SplitTarget {
        stmt: split_stmt,
        call: split_call,
        updated_split,
        n_arrays,
        indent,
    };
    build_unassigned_or_return_split_edits(op, &target, source, index, &mut edits)?;
    Some(edits)
}

/// Handles `return train_test_split(...)` or bare `train_test_split(...)` statements.
fn build_unassigned_or_return_split_edits(
    op: &PreSplitOp<'_>,
    target: &SplitTarget<'_, '_>,
    source: &str,
    index: &FileIndex<'_>,
    edits: &mut Vec<Replacement>,
) -> Option<()> {
    let x_train = fresh_name(index, "X_train");
    let x_test = fresh_name(index, "X_test");
    let (lhs, y_train_owned, ret_tuple) = if target.n_arrays == 2 {
        let y_train = fresh_name(index, "y_train");
        let y_test = fresh_name(index, "y_test");
        let lhs = format!("{x_train}, {x_test}, {y_train}, {y_test}");
        let ret = format!("{x_train}, {x_test}, {y_train}, {y_test}");
        (lhs, Some(y_train), ret)
    } else {
        (
            format!("{x_train}, {x_test}"),
            None,
            format!("{x_train}, {x_test}"),
        )
    };
    let post_lines = build_post_split_lines(
        op,
        &x_train,
        &x_test,
        y_train_owned.as_deref(),
        source,
        index,
    )?;
    let mut prefix_lines = vec![format!("{lhs} = {}", target.updated_split)];
    prefix_lines.extend(post_lines);
    let indent = target.indent;
    if target.stmt.kind() == "expression_statement"
        && target
            .stmt
            .named_children()
            .next()
            .is_some_and(|n| n.range() == target.call.range())
    {
        edits.push(Replacement {
            range: target.stmt.range(),
            text: prefix_lines.join(&format!("\n{indent}")),
        });
        return Some(());
    }
    if target.stmt.kind() == "return_statement" {
        let direct = target
            .stmt
            .named_children()
            .next()
            .is_some_and(|n| n.range() == target.call.range());
        let replacement = if direct {
            prefix_lines.push(format!("return {ret_tuple}"));
            prefix_lines.join(&format!("\n{indent}"))
        } else {
            let new_ret = replace_ranges(
                source,
                target.stmt.range(),
                &[(target.call.range(), format!("({ret_tuple})"))],
            );
            prefix_lines.push(new_ret);
            prefix_lines.join(&format!("\n{indent}"))
        };
        edits.push(Replacement {
            range: target.stmt.range(),
            text: replacement,
        });
        return Some(());
    }
    None
}

/// Builds the post-split fitting and transformation statements for `op`.
fn build_post_split_lines(
    op: &PreSplitOp<'_>,
    x_train: &str,
    x_test: &str,
    y_train: Option<&str>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<String>> {
    let mut lines = Vec::new();
    let enc_ref = if op.encoder_expr.kind() == "identifier" {
        op.encoder_expr.text().into_owned()
    } else if op.kind == PreSplitKind::Transform {
        let name = fresh_name(index, "transformer");
        lines.push(format!("{name} = {}", op.encoder_expr.text()));
        name
    } else {
        op.encoder_expr.text().into_owned()
    };
    match op.kind {
        PreSplitKind::FitOnly => {
            if op.y_expr.is_some() {
                let yt = y_train?;
                lines.push(format!("{enc_ref}.fit({x_train}, {yt})"));
            } else {
                lines.push(format!("{enc_ref}.fit({x_train})"));
            }
        }
        PreSplitKind::Resample => {
            let yt = y_train?;
            lines.push(format!(
                "{x_train}, {yt} = {enc_ref}.fit_resample({x_train}, {yt})"
            ));
        }
        PreSplitKind::Transform => {
            if let Some(ref cols) = op.target_cols {
                let df_name = op.target_var.as_deref()?;
                let train_expr = substitute_identifier(&op.x_expr, source, df_name, x_train);
                let test_expr = substitute_identifier(&op.x_expr, source, df_name, x_test);
                if let Some(ref y_expr) = op.y_expr {
                    let y_train_expr = substitute_identifier(y_expr, source, df_name, x_train);
                    lines.push(format!(
                        "{x_train}[{cols}] = {enc_ref}.fit_transform({train_expr}, {y_train_expr})"
                    ));
                } else {
                    lines.push(format!(
                        "{x_train}[{cols}] = {enc_ref}.fit_transform({train_expr})"
                    ));
                }
                lines.push(format!(
                    "{x_test}[{cols}] = {enc_ref}.transform({test_expr})"
                ));
            } else if op.y_expr.is_some() {
                let yt = y_train?;
                lines.push(format!(
                    "{x_train} = {enc_ref}.fit_transform({x_train}, {yt})"
                ));
                lines.push(format!("{x_test} = {enc_ref}.transform({x_test})"));
            } else {
                lines.push(format!("{x_train} = {enc_ref}.fit_transform({x_train})"));
                lines.push(format!("{x_test} = {enc_ref}.transform({x_test})"));
            }
        }
    }
    Some(lines)
}

/// Returns whether a call name is a scikit-learn or skfolio cross-validation helper.
fn is_cv_helper(name: &str) -> bool {
    matches!(
        name,
        "cross_val_score"
            | "cross_validate"
            | "cross_val_predict"
            | "learning_curve"
            | "validation_curve"
            | "permutation_test_score"
    )
}

/// Extracts `(estimator_arg, x_arg)` from a cross-validation helper call.
fn cv_call_est_and_x<'t>(call: &Node<'t>) -> Option<(Node<'t>, Node<'t>)> {
    if call.kind() != "call" {
        return None;
    }
    let fn_name = leaf_name(&call.field("function")?)?;
    if !is_cv_helper(&fn_name) {
        return None;
    }
    let (pos, kwargs) = split_call_args(call)?;
    let est = pos.first().cloned().or_else(|| {
        kwargs
            .iter()
            .find(|(k, _)| k == "estimator")
            .map(|(_, v)| v.clone())
    })?;
    let x_arg = pos.get(1).cloned().or_else(|| {
        kwargs
            .iter()
            .find(|(k, _)| k == "X")
            .map(|(_, v)| v.clone())
    })?;
    Some((est, x_arg))
}

/// Shared CV leakage rewriter wrapping pre-CV `fit_transform` and estimator in `make_pipeline`.
pub(super) fn wrap_prefit_in_pipeline(
    matched: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    if let Some((est, x_arg)) = cv_call_est_and_x(matched) {
        if let Some((enc, raw_x, _)) = parse_fit_transform_call(&x_arg) {
            return Some(vec![
                Replacement {
                    range: est.range(),
                    text: format!("make_pipeline({}, {})", enc.text(), est.text()),
                },
                Replacement {
                    range: x_arg.range(),
                    text: raw_x.text().into_owned(),
                },
            ]);
        }
        if x_arg.kind() == "identifier" {
            let cv_stmt = statement_around(matched.clone())?;
            let var = x_arg.text().into_owned();
            let (assign_stmt, rhs) = find_preceding_assign(&cv_stmt, &var)?;
            return wrap_prebound_cv(&assign_stmt, &var, &rhs, &est, &x_arg, source);
        }
        return None;
    }
    if matched.kind() == "call"
        && parse_fit_transform_call(matched).is_some()
        && let Some(parent_call) = matched.ancestors().find(|a| a.kind() == "call")
        && cv_call_est_and_x(&parent_call)
            .is_some_and(|(_, x_arg)| x_arg.range() == matched.range())
    {
        return wrap_prefit_in_pipeline(&parent_call, source);
    }
    let stmt = statement_around(matched.clone())?;
    let (left, right) = split_assign_stmt(&stmt)?;
    if left.kind() != "identifier" {
        return None;
    }
    let var = left.text().into_owned();
    let (est, x_arg) = find_following_cv_call(&stmt, &var)?;
    wrap_prebound_cv(&stmt, &var, &right, &est, &x_arg, source)
}

/// Rewrites a single-use `var = enc.fit_transform(X, ...)` + `cv(est, var, ...)` pair.
fn wrap_prebound_cv(
    assign_stmt: &Node<'_>,
    var: &str,
    rhs: &Node<'_>,
    est: &Node<'_>,
    x_arg: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let scope = enclosing_def_or_class(assign_stmt).unwrap_or_else(|| assign_stmt.root().root());
    scope_allows_rewrite(&scope)?;
    if value_refs_in_scope(&scope, var).len() != 2 {
        return None;
    }
    let (enc, raw_x, _) = parse_fit_transform_call(rhs)?;
    Some(vec![
        Replacement {
            range: full_stmt_removal_range(source, assign_stmt)?,
            text: String::new(),
        },
        Replacement {
            range: est.range(),
            text: format!("make_pipeline({}, {})", enc.text(), est.text()),
        },
        Replacement {
            range: x_arg.range(),
            text: raw_x.text().into_owned(),
        },
    ])
}

/// Finds the following cross-validation call whose `X` argument is `var`.
fn find_following_cv_call<'t>(assign_stmt: &Node<'t>, var: &str) -> Option<(Node<'t>, Node<'t>)> {
    for next in assign_stmt.next_all() {
        for call in next.dfs().filter(|n| n.kind() == "call") {
            if let Some((est, x_arg)) = cv_call_est_and_x(&call)
                && x_arg.kind() == "identifier"
                && x_arg.text() == var
            {
                return Some((est, x_arg));
            }
        }
    }
    None
}

/// Rewrites CVXPY `problem.constraints` in-place mutations to construct a new `Problem`.
pub(super) fn cvxpy_mutate_constraints(
    matched: &Node<'_>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let stmt = statement_around(matched.clone())?;
    let indent = indent_of(source, &stmt)?;
    let prob_ctor = |prob: &str| {
        module_import_alias(index, "cvxpy").map_or_else(
            || format!("type({prob})"),
            |alias| format!("{alias}.Problem"),
        )
    };
    if matched.kind() == "call" {
        let func = matched.field("function")?;
        let method = func.field("attribute")?.text();
        let constraints_attr = func.field("object")?;
        let prob = constraints_attr.field("object")?.text();
        let ctor = prob_ctor(&prob);
        let (pos, kwargs) = split_call_args(matched)?;
        if !kwargs.is_empty() {
            return None;
        }
        let new_list = match (method.as_ref(), pos.as_slice()) {
            ("append", [item]) => format!("[*{prob}.constraints, {}]", item.text()),
            ("extend", [items]) => {
                let expr = items.text();
                if matches!(
                    items.kind().as_ref(),
                    "boolean_operator"
                        | "comparison_operator"
                        | "conditional_expression"
                        | "not_operator"
                        | "lambda"
                ) {
                    format!("[*{prob}.constraints, *({expr})]")
                } else {
                    format!("[*{prob}.constraints, *{expr}]")
                }
            }
            ("clear", []) => "[]".to_owned(),
            ("insert", [idx, item]) => format!(
                "[*{prob}.constraints[:{}], {}, *{prob}.constraints[{}:]]",
                idx.text(),
                item.text(),
                idx.text()
            ),
            ("pop", []) => format!("{prob}.constraints[:-1]"),
            ("reverse", []) => format!("list(reversed({prob}.constraints))"),
            _ => return None,
        };
        return Some(vec![Replacement {
            range: stmt.range(),
            text: format!("{prob} = {ctor}({prob}.objective, {new_list})"),
        }]);
    }
    cvxpy_mutate_constraints_subscript(matched, &stmt, indent, source, index, &prob_ctor)
}

/// Rewrites subscript assignment, augmented assignment, or `del` on `problem.constraints[...]`.
fn cvxpy_mutate_constraints_subscript(
    matched: &Node<'_>,
    stmt: &Node<'_>,
    indent: &str,
    source: &str,
    index: &FileIndex<'_>,
    prob_ctor: &dyn Fn(&str) -> String,
) -> Option<Vec<Replacement>> {
    let sub = if matched.kind() == "delete_statement" {
        matched.named_children().next()?
    } else {
        matched.field("left")?
    };
    if sub.kind() != "subscript" {
        return None;
    }
    let constraints_attr = sub.field("value")?;
    if constraints_attr.kind() != "attribute"
        || constraints_attr.field("attribute")?.text() != "constraints"
    {
        return None;
    }
    let prob = constraints_attr.field("object")?.text();
    let tmp = fresh_name(index, "constraints");
    let ctor = prob_ctor(&prob);
    let mutated = replace_ranges(
        source,
        stmt.range(),
        &[(constraints_attr.range(), tmp.clone())],
    );
    Some(vec![Replacement {
        range: stmt.range(),
        text: format!(
            "{tmp} = list({prob}.constraints)\n{indent}{mutated}\n{indent}{prob} = {ctor}({prob}.objective, {tmp})"
        ),
    }])
}

/// Formats the acceptable CVXPY optimal status set using the file's `cvxpy` alias when present.
fn cvxpy_optimal_statuses(index: &FileIndex<'_>) -> String {
    module_import_alias(index, "cvxpy").map_or_else(
        || "{\"optimal\", \"optimal_inaccurate\"}".to_owned(),
        |cp| format!("{{{cp}.OPTIMAL, {cp}.OPTIMAL_INACCURATE}}"),
    )
}

/// Splits `if prob.solve():`, `assert prob.solve()`, or ternary truth tests into solve + status check.
pub(super) fn cvxpy_solve_as_status(
    matched: &Node<'_>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    if matched
        .ancestors()
        .any(|a| matches!(a.kind().as_ref(), "elif_clause" | "while_statement"))
    {
        return None;
    }
    let prob_node = matched.field("function")?.field("object")?;
    if prob_node.kind() != "identifier" {
        return None;
    }
    let stmt = statement_around(matched.clone())?;
    let indent = indent_of(source, &stmt)?;
    let prob = prob_node.text();
    let statuses = cvxpy_optimal_statuses(index);
    Some(vec![
        Replacement {
            range: stmt.range().start..stmt.range().start,
            text: format!("{}\n{indent}", matched.text()),
        },
        Replacement {
            range: matched.range(),
            text: format!("{prob}.status in {statuses}"),
        },
    ])
}

/// Rewrites `cp.sqrt(cp.square(x))` inside `Minimize(...)` to `cp.abs(x)`.
pub(super) fn cvxpy_sqrt_square_to_abs(
    matched: &Node<'_>,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let minimize = if matched.kind() == "call"
        && matched
            .field("function")
            .and_then(|f| leaf_name(&f))
            .is_some_and(|n| n == "Minimize")
    {
        Some(matched.clone())
    } else {
        matched.dfs().chain(matched.ancestors()).find(|n| {
            n.kind() == "call"
                && n.field("function")
                    .and_then(|f| leaf_name(&f))
                    .is_some_and(|name| name == "Minimize")
        })
    }?;
    let sqrt_call = minimize.dfs().find(|n| {
        n.kind() == "call"
            && n.field("function")
                .and_then(|f| leaf_name(&f))
                .is_some_and(|name| name == "sqrt")
    })?;
    let (sqrt_pos, sqrt_kw) = split_call_args(&sqrt_call)?;
    if sqrt_pos.len() != 1 || !sqrt_kw.is_empty() {
        return None;
    }
    let inner = &sqrt_pos[0];
    if inner.kind() != "call" || leaf_name(&inner.field("function")?)? != "square" {
        return None;
    }
    let (sq_pos, sq_kw) = split_call_args(inner)?;
    if sq_pos.len() != 1 || !sq_kw.is_empty() {
        return None;
    }
    let sqrt_fn = sqrt_call.field("function")?;
    let abs_fn = if sqrt_fn.kind() == "attribute" {
        format!("{}.abs", sqrt_fn.field("object")?.text())
    } else if let Some(cp) = module_import_alias(index, "cvxpy") {
        format!("{cp}.abs")
    } else {
        "abs".to_owned()
    };
    Some(vec![Replacement {
        range: sqrt_call.range(),
        text: format!("{abs_fn}({})", sq_pos[0].text()),
    }])
}

/// Inserts a solver status guard immediately after a standalone `prob.solve(...)` statement.
pub(super) fn cvxpy_check_solver_status(
    matched: &Node<'_>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let prob_node = matched.field("function")?.field("object")?;
    if prob_node.kind() != "identifier" {
        return None;
    }
    let stmt = statement_around(matched.clone())?;
    let is_standalone = stmt.named_children().next().is_some_and(|child| {
        child.range() == matched.range()
            || (child.kind() == "assignment"
                && child
                    .field("right")
                    .is_some_and(|r| r.range() == matched.range()))
    });
    if !is_standalone {
        return None;
    }
    let indent = indent_of(source, &stmt)?;
    let insert_at = line_end_after(&stmt, source)?;
    let prob = prob_node.text();
    let statuses = cvxpy_optimal_statuses(index);
    Some(vec![Replacement {
        range: insert_at..insert_at,
        text: format!(
            "\n{indent}if {prob}.status not in {statuses}:\n{indent}    raise RuntimeError(f\"Solver failed: {{{prob}.status}}\")"
        ),
    }])
}

fn function_param_names(func: &Node<'_>) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let Some(params) = func.field("parameters") else {
        return names;
    };
    for param in params.named_children() {
        match param.kind().as_ref() {
            "identifier" => {
                names.insert(param.text().into_owned());
            }
            "typed_parameter" => {
                if let Some(id) = param.named_children().find(|n| n.kind() == "identifier") {
                    names.insert(id.text().into_owned());
                }
            }
            "default_parameter" | "typed_default_parameter" => {
                if let Some(id) = param.field("name") {
                    names.insert(id.text().into_owned());
                }
            }
            _ => {}
        }
    }
    names
}

/// Extracts the root mutated identifier from a Hamilton mutation node.
fn hamilton_mutated_ident(node: &Node<'_>) -> Option<String> {
    let root = match node.kind().as_ref() {
        "subscript" => {
            let val = node.field("value")?;
            if val.kind() == "attribute"
                && val
                    .field("attribute")
                    .is_some_and(|a| matches!(a.text().as_ref(), "loc" | "iloc" | "at" | "iat"))
            {
                val.field("object")?
            } else {
                val
            }
        }
        "attribute" => node.field("object")?,
        "call" => node.field("function")?.field("object")?,
        _ => return None,
    };
    (root.kind() == "identifier").then(|| root.text().into_owned())
}

/// Protects mutated Hamilton node inputs by inserting `.copy()` at body start or on alias binding.
pub(super) fn hamilton_copy_mutated_param(
    matched: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let func = matched
        .ancestors()
        .find(|n| n.kind() == "function_definition")?;
    let target = hamilton_mutated_ident(matched)?;
    let params = function_param_names(&func);
    if params.contains(&target) {
        let insert = body_insertion_point(&func)?;
        let indent = indent_of(source, &insert)?;
        return Some(vec![Replacement {
            range: insert.range().start..insert.range().start,
            text: format!("{target} = {target}.copy()\n{indent}"),
        }]);
    }
    let stmt = statement_around(matched.clone())?;
    let (_, rhs) = find_preceding_assign(&stmt, &target)?;
    if rhs.kind() != "identifier" || !params.contains(rhs.text().as_ref()) {
        return None;
    }
    Some(vec![Replacement {
        range: rhs.range(),
        text: format!("{}.copy()", rhs.text()),
    }])
}

/// Parses a `for tr, te in splitter.split(...)` or `enumerate(...)` header.
fn parse_fold_loop_header<'t>(for_stmt: &Node<'t>) -> Option<(String, String, Node<'t>)> {
    if for_stmt.kind() != "for_statement" {
        return None;
    }
    let left = for_stmt.field("left")?;
    let right = for_stmt.field("right")?;
    if right.kind() == "call"
        && right
            .field("function")
            .and_then(|f| leaf_name(&f))
            .is_some_and(|n| n == "enumerate")
    {
        let (pos, _) = split_call_args(&right)?;
        let iter_arg = pos.first()?.clone();
        let parts: Vec<Node<'_>> = left
            .named_children()
            .filter(|n| n.kind() != "comment")
            .collect();
        if parts.len() != 2 {
            return None;
        }
        let pair = unpack_target_names(&parts[1])?;
        if pair.len() != 2 {
            return None;
        }
        return Some((pair[0].clone(), pair[1].clone(), iter_arg));
    }
    let pair = unpack_target_names(&left)?;
    if pair.len() != 2 {
        return None;
    }
    Some((pair[0].clone(), pair[1].clone(), right))
}

/// Extracts base expression `X` from `X[idx]` or `X.iloc[idx]`.
fn indexed_base_expr<'t>(expr: &Node<'t>, idx_name: &str) -> Option<Node<'t>> {
    if expr.kind() != "subscript" {
        return None;
    }
    let indices = subscript_indices(expr);
    if indices.len() != 1 || indices[0].kind() != "identifier" || indices[0].text() != idx_name {
        return None;
    }
    let val = expr.field("value")?;
    if val.kind() == "attribute" && val.field("attribute").is_some_and(|a| a.text() == "iloc") {
        return val.field("object");
    }
    Some(val)
}

/// Parsed training `Dataset` binding inside a `LightGBM` CV loop.
struct LgbTrainSet {
    dtr_var: String,
    ds_fn: String,
    x_base: String,
    y_base: Option<String>,
}

/// Rewrites a `LightGBM` booster-collection CV loop into `lgb.cv(..., return_cvbooster=True)`.
pub(super) fn lightgbm_manual_cv_loop(
    matched: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let (tr, te, split_call) = parse_fold_loop_header(matched)?;
    let stmts = block_stmts(&matched.field("body")?);
    let mut dtr_info: Option<LgbTrainSet> = None;
    let mut append_info: Option<(String, Node<'_>)> = None;
    for stmt in &stmts {
        if let Some((left, right)) = split_assign_stmt(stmt) {
            if right.kind() != "call"
                || leaf_name(&right.field("function")?).as_deref() != Some("Dataset")
            {
                return None;
            }
            let (pos, kwargs) = split_call_args(&right)?;
            let x_node = pos.first()?;
            if let Some(x_base) = indexed_base_expr(x_node, &tr) {
                if pos.len() > 2 || kwargs.iter().any(|(key, _)| key != "label") {
                    return None;
                }
                let y_base = match find_kw(&kwargs, "label").or_else(|| pos.get(1)) {
                    Some(y) => Some(indexed_base_expr(y, &tr)?.text().into_owned()),
                    None => None,
                };
                dtr_info = Some(LgbTrainSet {
                    dtr_var: left.text().into_owned(),
                    ds_fn: right.field("function")?.text().into_owned(),
                    x_base: x_base.text().into_owned(),
                    y_base,
                });
            } else if indexed_base_expr(x_node, &te).is_none() {
                return None;
            }
        } else if stmt.kind() == "expression_statement"
            && let Some(call) = stmt.named_children().next()
            && let Some((acc, arg)) = parse_append_call(&call)
        {
            append_info = Some((acc, arg));
        } else {
            return None;
        }
    }
    let train_set = dtr_info?;
    let (acc, train_call) = append_info?;
    let prev = prev_stmt(matched)?;
    if !is_empty_list_init(&prev, &acc) {
        return None;
    }
    build_lgb_cv_replacement(
        matched,
        &prev,
        &acc,
        &train_set,
        &train_call,
        &split_call,
        source,
    )
}

/// Formats the `lgb.cv(...)["cvbooster"].boosters` replacement for a `LightGBM` fold loop.
fn build_lgb_cv_replacement(
    for_stmt: &Node<'_>,
    init_stmt: &Node<'_>,
    acc: &str,
    train_set: &LgbTrainSet,
    train_call: &Node<'_>,
    split_call: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    if train_call.kind() != "call" || leaf_name(&train_call.field("function")?)? != "train" {
        return None;
    }
    let (pos, kwargs) = split_call_args(train_call)?;
    if pos.len() > 2 {
        return None;
    }
    let params_text = pos
        .first()
        .or_else(|| kwargs.iter().find(|(k, _)| k == "params").map(|(_, v)| v))?
        .text()
        .into_owned();
    let train_arg_text = pos
        .get(1)
        .or_else(|| {
            kwargs
                .iter()
                .find(|(k, _)| k == "train_set")
                .map(|(_, v)| v)
        })?
        .text()
        .into_owned();
    if train_arg_text != train_set.dtr_var {
        return None;
    }
    let train_fn = train_call.field("function")?;
    let cv_fn = if train_fn.kind() == "attribute" {
        format!("{}.cv", train_fn.field("object")?.text())
    } else {
        "cv".to_owned()
    };
    let ds_expr = train_set.y_base.as_deref().map_or_else(
        || format!("{}({})", train_set.ds_fn, train_set.x_base),
        |y| format!("{}({}, label={y})", train_set.ds_fn, train_set.x_base),
    );
    let mut extras = String::new();
    for (k, v) in kwargs {
        if !matches!(
            k.as_str(),
            "params" | "train_set" | "valid_sets" | "valid_names"
        ) {
            let _ = write!(extras, ", {k}={}", v.text());
        }
    }
    Some(vec![
        Replacement {
            range: full_stmt_removal_range(source, init_stmt)?,
            text: String::new(),
        },
        Replacement {
            range: for_stmt.range(),
            text: format!(
                "{acc} = {cv_fn}({params_text}, {ds_expr}{extras}, folds=list({}), return_cvbooster=True)[\"cvbooster\"].boosters",
                split_call.text()
            ),
        },
    ])
}

/// Parsed components of a per-confidence-level MAPIE loop.
struct MapieLoop<'a, 'n> {
    for_stmt: Node<'n>,
    ctor: &'a Node<'n>,
    conf_val: Node<'n>,
    level_var: String,
    iterable: Node<'n>,
    obj_name: String,
    fit_lines: Vec<String>,
    res_lhs: Node<'n>,
    res_rhs: Node<'n>,
    indent: &'a str,
}

/// Hoists a `for c in levels:` MAPIE fit + `predict_interval` loop into one multi-level call.
pub(super) fn mapie_refit_per_confidence(
    matched: &Node<'_>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let conf_val = keyword_arg(matched, "confidence_level")?;
    if conf_val.kind() != "identifier" {
        return None;
    }
    let level_var = conf_val.text().into_owned();
    let for_stmt = matched.ancestors().find(|n| n.kind() == "for_statement")?;
    if for_stmt.field("left")?.text() != level_var {
        return None;
    }
    if value_refs_in_scope(matched, &level_var).len() != 1 {
        return None;
    }
    let iterable = for_stmt.field("right")?;
    let indent = indent_of(source, &for_stmt)?;
    let stmts = block_stmts(&for_stmt.field("body")?);
    if stmts.len() < 3 {
        return None;
    }
    let (obj_lhs, obj_rhs) = split_assign_stmt(&stmts[0])?;
    if obj_lhs.kind() != "identifier" || obj_rhs.range() != matched.range() {
        return None;
    }
    let obj_name = obj_lhs.text().into_owned();
    let mut fit_lines = Vec::new();
    for mid in &stmts[1..stmts.len() - 1] {
        if mid.kind() != "expression_statement" || !value_refs_in_scope(mid, &level_var).is_empty()
        {
            return None;
        }
        let call = mid.named_children().next()?;
        if call.kind() != "call" {
            return None;
        }
        let func = call.field("function")?;
        if func.kind() != "attribute"
            || func.field("object")?.text() != obj_name
            || !matches!(
                func.field("attribute")?.text().as_ref(),
                "fit" | "fit_conformalize" | "conformalize"
            )
        {
            return None;
        }
        fit_lines.push(mid.text().into_owned());
    }
    let (res_lhs, res_rhs) = split_assign_stmt(stmts.last()?)?;
    if !value_refs_in_scope(&res_rhs, &level_var).is_empty() {
        return None;
    }
    let parsed = MapieLoop {
        for_stmt,
        ctor: matched,
        conf_val,
        level_var,
        iterable,
        obj_name,
        fit_lines,
        res_lhs,
        res_rhs,
        indent,
    };
    build_mapie_hoisted(&parsed, source, index)
}

/// Emits the hoisted multi-level MAPIE statements replacing `parsed.for_stmt`.
fn build_mapie_hoisted(
    parsed: &MapieLoop<'_, '_>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    if parsed.res_lhs.kind() != "subscript" {
        return None;
    }
    let indices = subscript_indices(&parsed.res_lhs);
    if indices.len() != 1 || indices[0].text() != parsed.level_var {
        return None;
    }
    let dict_name = parsed.res_lhs.field("value")?.text();
    let rhs_text = parsed.res_rhs.text();
    let pred_prefix = format!("{}.predict_interval(", parsed.obj_name);
    if !rhs_text.starts_with(&pred_prefix) || !rhs_text.ends_with("[1][:, :, 0]") {
        return None;
    }
    let pred_call = rhs_text.strip_suffix("[:, :, 0]")?;
    let levels_var = fresh_name(index, "levels");
    let idx_var = fresh_name(index, "i");
    let pis_var = fresh_name(index, "y_intervals");
    let new_ctor = replace_ranges(
        source,
        parsed.ctor.range(),
        &[(parsed.conf_val.range(), levels_var.clone())],
    );
    let mut lines = vec![
        format!("{levels_var} = list({})", parsed.iterable.text()),
        format!("{} = {new_ctor}", parsed.obj_name),
    ];
    lines.extend(parsed.fit_lines.iter().cloned());
    lines.push(format!("{pis_var} = {pred_call}"));
    lines.push(format!(
        "for {idx_var}, {} in enumerate({levels_var}):",
        parsed.level_var
    ));
    lines.push(format!(
        "    {dict_name}[{}] = {pis_var}[:, :, {idx_var}]",
        parsed.level_var
    ));
    Some(vec![Replacement {
        range: parsed.for_stmt.range(),
        text: lines.join(&format!("\n{}", parsed.indent)),
    }])
}

/// Copies `h` from `.predict(h=..., level=...)` into preceding `.fit(..., prediction_intervals=...)`.
pub(super) fn mlforecast_intervals_calibration(
    matched: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let model_name = matched.field("function")?.field("object")?.text();
    let (pos, _) = split_call_args(matched)?;
    let h_arg = keyword_arg(matched, "h").or_else(|| pos.first().cloned())?;
    let h_text = h_arg.text();
    let pred_stmt = statement_around(matched.clone())?;
    let fit_call = pred_stmt.prev_all().find_map(|prev| {
        if prev.kind() != "expression_statement" {
            return None;
        }
        let call = prev.named_children().next()?;
        let func = call.field("function")?;
        (call.kind() == "call"
            && func.kind() == "attribute"
            && func.field("object")?.text() == model_name
            && func.field("attribute")?.text() == "fit")
            .then_some(call)
    })?;
    let pi_val = format!("PredictionIntervals(n_windows=2, h={h_text})");
    let edit = if keyword_arg(&fit_call, "prediction_intervals").is_some() {
        replace_kwarg_value(&fit_call, "prediction_intervals", &pi_val)?
    } else {
        insert_kwarg(&fit_call, source, "prediction_intervals", &pi_val)?
    };
    Some(vec![edit])
}

/// Counts statically known constraint dimensions on a pymoo `out["G"]` / `out["H"]` RHS.
fn count_pymoo_constraints(rhs: &Node<'_>, stmt: &Node<'_>, depth: usize) -> Option<usize> {
    if depth > 3 {
        return None;
    }
    match rhs.kind().as_ref() {
        "list" | "tuple" => {
            let items: Vec<Node<'_>> = rhs
                .named_children()
                .filter(|n| n.kind() != "comment")
                .collect();
            if items.is_empty() || items.iter().any(|n| n.kind() == "list_splat") {
                return None;
            }
            Some(items.len())
        }
        "call" => {
            let fn_name = leaf_name(&rhs.field("function")?)?;
            if matches!(fn_name.as_str(), "column_stack" | "vstack") {
                let (pos, _) = split_call_args(rhs)?;
                return count_pymoo_constraints(pos.first()?, stmt, depth + 1);
            }
            None
        }
        "attribute" if rhs.field("attribute").is_some_and(|a| a.text() == "T") => {
            count_pymoo_constraints(&rhs.field("object")?, stmt, depth + 1)
        }
        "binary_operator"
        | "unary_operator"
        | "subscript"
        | "integer"
        | "float"
        | "parenthesized_expression" => Some(1),
        "identifier" => {
            let (prev_stmt, prev_rhs) = find_preceding_assign(stmt, &rhs.text())?;
            count_pymoo_constraints(&prev_rhs, &prev_stmt, depth + 1)
        }
        _ => None,
    }
}

/// Inserts `n_ieq_constr=N` or `n_eq_constr=N` into `super().__init__(...)` for pymoo problems.
pub(super) fn pymoo_declare_constraints(
    matched: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let indices = subscript_indices(matched);
    if indices.len() != 1 {
        return None;
    }
    let kwarg_name = match python_string_literal(&indices[0])?.as_str() {
        "G" => "n_ieq_constr",
        "H" => "n_eq_constr",
        _ => return None,
    };
    let assign = matched.parent()?;
    if assign.kind() != "assignment"
        || assign
            .field("left")
            .is_none_or(|left| left.range() != matched.range())
    {
        return None;
    }
    let stmt = statement_around(assign.clone())?;
    let count = count_pymoo_constraints(&assign.field("right")?, &stmt, 0)?;
    let class_def = matched
        .ancestors()
        .find(|n| n.kind() == "class_definition")?;
    let super_init = class_def.dfs().find(|n| {
        n.kind() == "call"
            && n.field("function")
                .is_some_and(|f| f.text() == "super().__init__")
    })?;
    Some(vec![insert_kwarg(
        &super_init,
        source,
        kwarg_name,
        &count.to_string(),
    )?])
}

/// Hoists a subsequent `train, test = train_test_split(returns, ...)` above `.fit(returns)`.
pub(super) fn skfolio_fit_on_holdout(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let (fit_pos, fit_kwargs) = split_call_args(&call)?;
    let data_arg = fit_pos.first()?;
    if data_arg.kind() != "identifier" {
        return None;
    }
    let data_name = data_arg.text().into_owned();
    let fit_stmt = statement_around(call.clone())?;
    let indent = indent_of(source, &fit_stmt)?;
    let (split_stmt, split_call, names) = find_subsequent_split_assign(&fit_stmt, &data_name)?;
    if !split_hoist_safe(&fit_stmt, &split_stmt, &split_call) {
        return None;
    }
    let mut edits = vec![
        Replacement {
            range: fit_stmt.range().start..fit_stmt.range().start,
            text: format!("{}\n{indent}", split_stmt.text()),
        },
        Replacement {
            range: data_arg.range(),
            text: names[0].clone(),
        },
        Replacement {
            range: full_stmt_removal_range(source, &split_stmt)?,
            text: String::new(),
        },
    ];
    if let Some(y_arg) = fit_pos.get(1).or_else(|| find_kw(&fit_kwargs, "y")) {
        let (split_pos, _) = split_call_args(&split_call)?;
        if split_pos.get(1)?.text() != y_arg.text() {
            return None;
        }
        edits.push(Replacement {
            range: y_arg.range(),
            text: names[2].clone(),
        });
    }
    Some(edits)
}

/// Finds a subsequent `train, test = train_test_split(data_name, ...)` statement in the same block.
fn find_subsequent_split_assign<'t>(
    fit_stmt: &Node<'t>,
    data_name: &str,
) -> Option<(Node<'t>, Node<'t>, Vec<String>)> {
    for next in fit_stmt.next_all() {
        let Some((left, right)) = split_assign_stmt(&next) else {
            continue;
        };
        if right.kind() != "call"
            || right
                .field("function")
                .and_then(|f| leaf_name(&f))
                .is_none_or(|n| n != "train_test_split")
        {
            continue;
        }
        let (pos, _) = split_call_args(&right)?;
        if pos.first().is_some_and(|a| a.text() == data_name)
            && let Some(names) = unpack_target_names(&left)
            && names.len() == pos.len() * 2
        {
            return Some((next, right, names));
        }
    }
    None
}

/// Verifies no statement in `[fit_stmt, split_stmt)` binds a variable read by `split_call`.
fn split_hoist_safe(fit_stmt: &Node<'_>, split_stmt: &Node<'_>, split_call: &Node<'_>) -> bool {
    let used: BTreeSet<String> = split_call
        .dfs()
        .filter(|n| n.kind() == "identifier" && !is_bound(n))
        .map(|n| n.text().into_owned())
        .collect();
    let mut cursor = Some(fit_stmt.clone());
    while let Some(stmt) = cursor {
        if stmt.range() == split_stmt.range() {
            return true;
        }
        let binds_used = stmt
            .dfs()
            .any(|n| n.kind() == "identifier" && is_bound(&n) && used.contains(n.text().as_ref()));
        if binds_used {
            return false;
        }
        cursor = stmt.next();
    }
    false
}

/// Checks whether the module already enables scikit-learn metadata routing.
fn module_enables_metadata_routing(root: &Node<'_>) -> bool {
    root.dfs().any(|n| {
        n.kind() == "call"
            && n.field("function")
                .and_then(|f| leaf_name(&f))
                .is_some_and(|name| matches!(name.as_str(), "set_config" | "config_context"))
            && keyword_arg(&n, "enable_metadata_routing").is_some_and(|v| v.kind() == "true")
    })
}

/// Wraps skfolio fit in `config_context(enable_metadata_routing=True)` or requests `implied_vol`.
pub(super) fn skfolio_metadata_routing(
    matched: &Node<'_>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let root = matched.root().root();
    if !module_enables_metadata_routing(&root) {
        let stmt = statement_around(matched.clone())?;
        let indent = indent_of(source, &stmt)?;
        let ctx = if has_direct_import(index, "config_context") {
            "config_context".to_owned()
        } else if let Some(sk) = module_import_alias(index, "sklearn") {
            format!("{sk}.config_context")
        } else {
            "config_context".to_owned()
        };
        let body = indent_block_text(&stmt.text());
        return Some(vec![Replacement {
            range: stmt.range(),
            text: format!("with {ctx}(enable_metadata_routing=True):\n{indent}{body}"),
        }]);
    }
    let stmt = statement_around(matched.clone())?;
    let model = matched.field("function")?.field("object")?;
    let ic_call = find_implied_covariance_call(&model, &stmt, 0)?;
    if ic_call.parent().is_some_and(|p| {
        p.kind() == "attribute"
            && p.field("attribute")
                .is_some_and(|a| a.text() == "set_fit_request")
    }) {
        return None;
    }
    Some(vec![Replacement {
        range: ic_call.range().end..ic_call.range().end,
        text: ".set_fit_request(implied_vol=True)".to_owned(),
    }])
}

/// Traces an inline or locally assigned `ImpliedCovariance(...)` constructor call.
fn find_implied_covariance_call<'t>(
    expr: &Node<'t>,
    stmt: &Node<'t>,
    depth: usize,
) -> Option<Node<'t>> {
    if depth > 4 {
        return None;
    }
    if let Some(found) = expr.dfs().find(|n| {
        n.kind() == "call"
            && n.field("function")
                .and_then(|f| leaf_name(&f))
                .is_some_and(|name| name == "ImpliedCovariance")
    }) {
        return Some(found);
    }
    if expr.kind() == "identifier" {
        let (prev_stmt, rhs) = find_preceding_assign(stmt, &expr.text())?;
        return find_implied_covariance_call(&rhs, &prev_stmt, depth + 1);
    }
    for kw in ["prior_estimator", "covariance_estimator"] {
        for call in expr.dfs().filter(|n| n.kind() == "call") {
            if let Some(val) = keyword_arg(&call, kw)
                && val.kind() == "identifier"
                && let Some((prev_stmt, rhs)) = find_preceding_assign(stmt, &val.text())
                && let Some(found) = find_implied_covariance_call(&rhs, &prev_stmt, depth + 1)
            {
                return Some(found);
            }
        }
    }
    None
}

/// Inserts a `FailedPortfolio` guard immediately before the statement accessing portfolio fields.
pub(super) fn skfolio_guard_failed_portfolio(
    matched: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    if matched.kind() != "attribute" {
        return None;
    }
    let obj = matched.field("object")?;
    if obj.kind() != "identifier" {
        return None;
    }
    let stmt = statement_around(matched.clone())?;
    let indent = indent_of(source, &stmt)?;
    let name = obj.text();
    Some(vec![Replacement {
        range: stmt.range().start..stmt.range().start,
        text: format!(
            "if isinstance({name}, FailedPortfolio):\n{indent}    raise RuntimeError({name}.optimization_error)\n{indent}"
        ),
    }])
}

/// Traces an uncalibrated `class_weight` estimator to its constructor and wraps in `CalibratedClassifierCV`.
pub(super) fn sklearn_calibrate_balanced(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    let est = extract_uncalibrated_estimator(matched)?;
    let stmt = statement_around(matched.clone())?;
    let ctor = trace_estimator_ctor(&est, &stmt, 0)?;
    if ctor
        .field("function")
        .and_then(|f| leaf_name(&f))
        .is_some_and(|n| {
            matches!(
                n.as_str(),
                "CalibratedClassifierCV" | "VennAbersCalibrator" | "TopLabelCalibrator"
            )
        })
    {
        return None;
    }
    Some(vec![Replacement {
        range: ctor.range(),
        text: format!("CalibratedClassifierCV({})", ctor.text()),
    }])
}

/// Extracts the estimator node from `log_loss`, `brier_score_loss`, `predict_proba`, or CV calls.
fn extract_uncalibrated_estimator<'t>(matched: &Node<'t>) -> Option<Node<'t>> {
    let node = if matched.kind() == "expression_statement" {
        matched.named_children().next()?
    } else {
        matched.clone()
    };
    if node.kind() == "assignment" {
        let rhs = node.field("right")?;
        return predict_proba_receiver(&rhs);
    }
    if node.kind() != "call" {
        return None;
    }
    let fn_name = leaf_name(&node.field("function")?)?;
    if matches!(fn_name.as_str(), "cross_val_score" | "cross_validate") {
        let (pos, kwargs) = split_call_args(&node)?;
        return pos.first().cloned().or_else(|| {
            kwargs
                .iter()
                .find(|(k, _)| k == "estimator")
                .map(|(_, v)| v.clone())
        });
    }
    if matches!(fn_name.as_str(), "log_loss" | "brier_score_loss") {
        for arg in call_arg_nodes(&node)? {
            let val = if arg.kind() == "keyword_argument" {
                arg.field("value")?
            } else {
                arg
            };
            if let Some(est) = predict_proba_receiver(&val) {
                return Some(est);
            }
        }
    }
    None
}

/// Unwraps `$EST.predict_proba(...)` or `$EST.predict_proba(...)[...]` to `$EST`.
fn predict_proba_receiver<'t>(node: &Node<'t>) -> Option<Node<'t>> {
    let call = if node.kind() == "subscript" {
        node.field("value")?
    } else {
        node.clone()
    };
    if call.kind() != "call" {
        return None;
    }
    let func = call.field("function")?;
    if func.kind() == "attribute" && func.field("attribute")?.text() == "predict_proba" {
        return func.field("object");
    }
    None
}

/// Follows an estimator expression back to its unfitted constructor call.
fn trace_estimator_ctor<'t>(expr: &Node<'t>, stmt: &Node<'t>, depth: usize) -> Option<Node<'t>> {
    if depth > 4 {
        return None;
    }
    if expr.kind() == "call" {
        if let Some(func) = expr.field("function")
            && func.kind() == "attribute"
            && func.field("attribute").is_some_and(|a| a.text() == "fit")
        {
            return trace_estimator_ctor(&func.field("object")?, stmt, depth + 1);
        }
        return Some(expr.clone());
    }
    if expr.kind() == "identifier" {
        let (prev_stmt, rhs) = find_preceding_assign(stmt, &expr.text())?;
        return trace_estimator_ctor(&rhs, &prev_stmt, depth + 1);
    }
    None
}

/// Canonical key identifying mergeable `cross_val_score` calls that differ only in `scoring`.
#[derive(PartialEq, Eq)]
struct CvScoreKey {
    fn_text: String,
    positional: Vec<String>,
    other_kwargs: BTreeMap<String, String>,
}

/// Parses a `cross_val_score` call with an explicit string literal `scoring=` argument.
fn parse_scored_cv_call(call: &Node<'_>) -> Option<(CvScoreKey, String, Vec<String>)> {
    if call.kind() != "call" || leaf_name(&call.field("function")?)? != "cross_val_score" {
        return None;
    }
    let (pos, kwargs) = split_call_args(call)?;
    let mut scoring: Option<String> = None;
    let mut other_kwargs = BTreeMap::new();
    let mut ordered_other_args: Vec<String> = pos.iter().map(|n| n.text().into_owned()).collect();
    for (k, v) in kwargs {
        if k == "scoring" {
            scoring = python_string_literal(&v);
        } else {
            ordered_other_args.push(format!("{k}={}", v.text()));
            other_kwargs.insert(k, v.text().into_owned());
        }
    }
    let metric = scoring?;
    let key = CvScoreKey {
        fn_text: call.field("function")?.text().into_owned(),
        positional: pos.into_iter().map(|n| n.text().into_owned()).collect(),
        other_kwargs,
    };
    Some((key, metric, ordered_other_args))
}

/// Merges sibling `cross_val_score` calls with explicit literal `scoring=` into `cross_validate`.
pub(super) fn sklearn_merge_cross_val_score(
    matched: &Node<'_>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let (key, first_metric, other_args) = parse_scored_cv_call(matched)?;
    let first_stmt = statement_around(matched.clone())?;
    let indent = indent_of(source, &first_stmt)?;
    let used_vars: BTreeSet<String> = matched
        .dfs()
        .filter(|n| n.kind() == "identifier" && !is_bound(n))
        .map(|n| n.text().into_owned())
        .collect();
    let mut calls = vec![(matched.clone(), first_metric.clone())];
    let mut seen_metrics = BTreeSet::from([first_metric]);
    for call in first_stmt
        .dfs()
        .filter(|n| n.kind() == "call" && n.range() != matched.range())
    {
        if let Some((other_key, metric, _)) = parse_scored_cv_call(&call)
            && other_key == key
            && seen_metrics.insert(metric.clone())
        {
            calls.push((call, metric));
        }
    }
    for next in first_stmt.next_all() {
        if next.kind() == "comment" {
            continue;
        }
        if !matches!(
            next.kind().as_ref(),
            "expression_statement" | "return_statement"
        ) || next.dfs().any(|n| {
            n.kind() == "identifier" && is_bound(&n) && used_vars.contains(n.text().as_ref())
        }) {
            break;
        }
        for call in next.dfs().filter(|n| n.kind() == "call") {
            if let Some((other_key, metric, _)) = parse_scored_cv_call(&call)
                && other_key == key
                && seen_metrics.insert(metric.clone())
            {
                calls.push((call, metric));
            }
        }
    }
    if calls.len() < 2 {
        return None;
    }
    let cv_var = fresh_name(index, "cv_result");
    let cv_fn = key.fn_text.replacen("cross_val_score", "cross_validate", 1);
    let metrics_list = calls
        .iter()
        .map(|(_, m)| format!("\"{m}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let mut edits = vec![Replacement {
        range: first_stmt.range().start..first_stmt.range().start,
        text: format!(
            "{cv_var} = {cv_fn}({}, scoring=[{metrics_list}])\n{indent}",
            other_args.join(", ")
        ),
    }];
    if cv_fn == "cross_validate" {
        match ensure_from_import(
            &matched.root().root(),
            source,
            "sklearn.model_selection",
            &cv_fn,
            index,
        ) {
            ImportPlan::Conflict => return None,
            ImportPlan::Present => {}
            ImportPlan::Insert(edit) => edits.push(edit),
        }
    }
    for (call, metric) in calls {
        edits.push(Replacement {
            range: call.range(),
            text: format!("{cv_var}[\"test_{metric}\"]"),
        });
    }
    Some(edits)
}

/// Resolves `(cv_expr, groups_expr)` from a manual CV loop iterable.
fn manual_cv_spec(iter_expr: &Node<'_>) -> Option<(String, Option<String>)> {
    if iter_expr.kind() == "call"
        && let Some(func) = iter_expr.field("function")
        && func.kind() == "attribute"
        && func.field("attribute").is_some_and(|a| a.text() == "split")
    {
        let splitter = func.field("object")?.text().into_owned();
        let (pos, kwargs) = split_call_args(iter_expr)?;
        let groups = kwargs
            .iter()
            .find(|(k, _)| k == "groups")
            .map(|(_, v)| v.text().into_owned())
            .or_else(|| pos.get(2).map(|v| v.text().into_owned()));
        return Some((splitter, groups));
    }
    Some((iter_expr.text().into_owned(), None))
}

/// Maps a known metric expression on fold validation rows to `(scoring_kw, negate)`.
fn manual_cv_metric_spec(
    expr: &Node<'_>,
    est: &str,
    x_name: &str,
    y_name: &str,
    te: &str,
) -> Option<(Option<&'static str>, bool)> {
    if expr.kind() != "call" {
        return None;
    }
    let func = expr.field("function")?;
    let (pos, kwargs) = split_call_args(expr)?;
    if !kwargs.is_empty() {
        return None;
    }
    if func.kind() == "attribute"
        && func.field("object")?.text() == est
        && func.field("attribute")?.text() == "score"
        && pos.len() == 2
        && indexed_base_expr(&pos[0], te)?.text() == x_name
        && indexed_base_expr(&pos[1], te)?.text() == y_name
    {
        return Some((None, false));
    }
    let metric = leaf_name(&func)?;
    if pos.len() != 2 || indexed_base_expr(&pos[0], te)?.text() != y_name {
        return None;
    }
    let pred = &pos[1];
    if pred.kind() != "call" {
        return None;
    }
    let pfn = pred.field("function")?;
    let (pred_pos, pkw) = split_call_args(pred)?;
    if pfn.kind() != "attribute"
        || pfn.field("object")?.text() != est
        || pfn.field("attribute")?.text() != "predict"
        || !pkw.is_empty()
        || pred_pos.len() != 1
        || indexed_base_expr(&pred_pos[0], te)?.text() != x_name
    {
        return None;
    }
    match metric.as_str() {
        "r2_score" => Some((Some("r2"), false)),
        "accuracy_score" => Some((Some("accuracy"), false)),
        "f1_score" => Some((Some("f1"), false)),
        "mean_squared_error" => Some((Some("neg_mean_squared_error"), true)),
        "mean_absolute_error" => Some((Some("neg_mean_absolute_error"), true)),
        _ => None,
    }
}

/// Parsed manual CV loop header and fit context.
struct CvLoopCtx {
    est: String,
    x_name: String,
    y_name: String,
    te: String,
    cv_expr: String,
    groups_arg: String,
}

/// Rewrites Arm 1 & Arm 5 manual CV score-append and OOF-fill loops to `cross_val_score`/`cross_val_predict`.
pub(super) fn sklearn_manual_cv_loop(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    let (tr, te, iter_expr) = parse_fold_loop_header(matched)?;
    let (cv_expr, groups) = manual_cv_spec(&iter_expr)?;
    let stmts = block_stmts(&matched.field("body")?);
    if stmts.len() != 2 {
        return None;
    }
    let fit_call = stmts[0].named_children().next()?;
    let (est_node, x_tr, y_tr) = parse_fit_call(&fit_call)?;
    if est_node.kind() != "identifier"
        || matched
            .next_all()
            .any(|stmt| !value_refs_in_scope(&stmt, &est_node.text()).is_empty())
    {
        return None;
    }
    let ctx = CvLoopCtx {
        est: est_node.text().into_owned(),
        x_name: indexed_base_expr(&x_tr, &tr)?.text().into_owned(),
        y_name: indexed_base_expr(&y_tr?, &tr)?.text().into_owned(),
        te,
        cv_expr,
        groups_arg: groups.map_or_else(String::new, |g| format!(", groups={g}")),
    };
    if stmts[1].kind() == "expression_statement"
        && let Some(call) = stmts[1].named_children().next()
        && let Some((acc, arg)) = parse_append_call(&call)
        && let Some((scoring, negate)) =
            manual_cv_metric_spec(&arg, &ctx.est, &ctx.x_name, &ctx.y_name, &ctx.te)
    {
        let prev = prev_stmt(matched)?;
        if !is_empty_list_init(&prev, &acc) {
            return None;
        }
        let scoring_arg = scoring.map_or_else(String::new, |s| format!(", scoring=\"{s}\""));
        let expr = format!(
            "cross_val_score({}, {}, {}, cv={}{}{scoring_arg})",
            ctx.est, ctx.x_name, ctx.y_name, ctx.cv_expr, ctx.groups_arg
        );
        let rhs = if negate {
            format!("(-{expr}).tolist()")
        } else {
            format!("{expr}.tolist()")
        };
        return Some(vec![
            Replacement {
                range: full_stmt_removal_range(source, &prev)?,
                text: String::new(),
            },
            Replacement {
                range: matched.range(),
                text: format!("{acc} = {rhs}"),
            },
        ]);
    }
    let splitter = iter_expr.field("function")?.field("object")?;
    let ctor = trace_estimator_ctor(&splitter, matched, 0)?;
    if !matches!(
        leaf_name(&ctor.field("function")?)?.as_str(),
        "KFold"
            | "StratifiedKFold"
            | "GroupKFold"
            | "StratifiedGroupKFold"
            | "LeaveOneOut"
            | "LeaveOneGroupOut"
    ) {
        return None;
    }
    rewrite_manual_oof_loop(matched, &stmts[1], &ctx, source)
}

/// Rewrites an out-of-fold assignment loop into `cross_val_predict`.
fn rewrite_manual_oof_loop(
    for_stmt: &Node<'_>,
    assign_stmt: &Node<'_>,
    ctx: &CvLoopCtx,
    source: &str,
) -> Option<Vec<Replacement>> {
    let (lhs, rhs) = split_assign_stmt(assign_stmt)?;
    let oof_var = indexed_base_expr(&lhs, &ctx.te)?;
    if oof_var.kind() != "identifier" || rhs.kind() != "call" {
        return None;
    }
    let func = rhs.field("function")?;
    if func.kind() != "attribute" || func.field("object")?.text() != ctx.est {
        return None;
    }
    let method = func.field("attribute")?.text();
    if !matches!(
        method.as_ref(),
        "predict" | "predict_proba" | "decision_function"
    ) {
        return None;
    }
    let (pos, kwargs) = split_call_args(&rhs)?;
    if !kwargs.is_empty()
        || pos.len() != 1
        || indexed_base_expr(&pos[0], &ctx.te)?.text() != ctx.x_name
    {
        return None;
    }
    let method_arg = if method == "predict" {
        String::new()
    } else {
        format!(", method=\"{method}\"")
    };
    let oof_name = oof_var.text();
    let mut edits = Vec::new();
    if let Some(prev) = prev_stmt(for_stmt)
        && is_oof_array_init(&prev, &oof_name)
    {
        edits.push(Replacement {
            range: full_stmt_removal_range(source, &prev)?,
            text: String::new(),
        });
    }
    edits.push(Replacement {
        range: for_stmt.range(),
        text: format!(
            "{oof_name} = cross_val_predict({}, {}, {}, cv={}{}{method_arg})",
            ctx.est, ctx.x_name, ctx.y_name, ctx.cv_expr, ctx.groups_arg
        ),
    });
    Some(edits)
}

/// Detects pre-allocation statements such as `oof = np.full(...)`, `np.zeros(...)`, or `np.empty(...)`.
fn is_oof_array_init(stmt: &Node<'_>, var: &str) -> bool {
    let Some((left, right)) = split_assign_stmt(stmt) else {
        return false;
    };
    left.kind() == "identifier"
        && left.text() == var
        && right.kind() == "call"
        && right
            .field("function")
            .and_then(|f| leaf_name(&f))
            .is_some_and(|n| {
                matches!(
                    n.as_str(),
                    "full" | "zeros" | "empty" | "full_like" | "zeros_like" | "empty_like"
                )
            })
}

/// Shared context for manual importance and partial-dependence loops.
struct ImpLoopCtx {
    x_orig: String,
    x_copy: String,
    acc: String,
}

/// Rewrites Arm 1 permutation-importance and Arm 2 partial-dependence loops.
pub(super) fn sklearn_manual_importance_loop(
    matched: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    if matched.kind() == "for_statement" {
        return None;
    }
    let for_stmt = matched.ancestors().find(|n| n.kind() == "for_statement")?;
    let stmts = block_stmts(&for_stmt.field("body")?);
    if stmts.len() != 3 {
        return None;
    }
    let (copy_lhs, copy_rhs) = split_assign_stmt(&stmts[0])?;
    if copy_lhs.kind() != "identifier" || copy_rhs.kind() != "call" {
        return None;
    }
    let copy_fn = copy_rhs.field("function")?;
    if copy_fn.kind() != "attribute" || copy_fn.field("attribute")?.text() != "copy" {
        return None;
    }
    let append_call = stmts[2].named_children().next()?;
    let (acc, appended) = parse_append_call(&append_call)?;
    let prev = prev_stmt(&for_stmt)?;
    if !is_empty_list_init(&prev, &acc) {
        return None;
    }
    let ctx = ImpLoopCtx {
        x_orig: copy_fn.field("object")?.text().into_owned(),
        x_copy: copy_lhs.text().into_owned(),
        acc,
    };
    let loop_var = for_stmt.field("left")?.text().into_owned();
    if matched.kind() == "assignment"
        && matched
            .field("right")
            .is_some_and(|r| r.kind() == "identifier" && r.text() == loop_var)
    {
        return rewrite_partial_dependence_loop(&for_stmt, &prev, matched, &ctx, &appended, source);
    }
    rewrite_permutation_importance_loop(&for_stmt, &prev, &ctx, &appended, source)
}

/// Rewrites a column-shuffle importance loop into `permutation_importance(..., n_repeats=1, random_state=0)`.
fn rewrite_permutation_importance_loop(
    for_stmt: &Node<'_>,
    init_stmt: &Node<'_>,
    ctx: &ImpLoopCtx,
    appended: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let columns = for_stmt.field("right")?.text();
    if columns != format!("{}.columns", ctx.x_orig)
        && columns != format!("range({}.shape[1])", ctx.x_orig)
    {
        return None;
    }
    if appended.kind() != "binary_operator" || appended.field("operator")?.text() != "-" {
        return None;
    }
    let baseline = parse_importance_score(&appended.field("left")?, &ctx.x_orig)?;
    let (est, y_expr, scoring) = parse_importance_score(&appended.field("right")?, &ctx.x_copy)?;
    if baseline != (est.clone(), y_expr.clone(), scoring)
        || scoring.is_some_and(|metric| metric.starts_with("neg_"))
    {
        return None;
    }
    let scoring_arg = scoring.map_or_else(String::new, |s| format!(", scoring=\"{s}\""));
    Some(vec![
        Replacement {
            range: full_stmt_removal_range(source, init_stmt)?,
            text: String::new(),
        },
        Replacement {
            range: for_stmt.range(),
            text: format!(
                "{} = permutation_importance({est}, {}, {y_expr}{scoring_arg}, n_repeats=1, random_state=0).importances_mean.tolist()",
                ctx.acc, ctx.x_orig
            ),
        },
    ])
}

/// Parses `est.score(x_copy, y)` or `metric(y, est.predict(x_copy))`.
fn parse_importance_score(
    expr: &Node<'_>,
    x_copy: &str,
) -> Option<(String, String, Option<&'static str>)> {
    if expr.kind() != "call" {
        return None;
    }
    let func = expr.field("function")?;
    let (pos, kwargs) = split_call_args(expr)?;
    if !kwargs.is_empty() || pos.len() != 2 {
        return None;
    }
    if func.kind() == "attribute"
        && func.field("attribute")?.text() == "score"
        && pos[0].text() == x_copy
    {
        return Some((
            func.field("object")?.text().into_owned(),
            pos[1].text().into_owned(),
            None,
        ));
    }
    let metric = leaf_name(&func)?;
    let pred = &pos[1];
    if pred.kind() != "call" {
        return None;
    }
    let pfn = pred.field("function")?;
    let (pred_pos, pkw) = split_call_args(pred)?;
    if pfn.kind() != "attribute"
        || pfn.field("attribute")?.text() != "predict"
        || !pkw.is_empty()
        || pred_pos.len() != 1
        || pred_pos[0].text() != x_copy
    {
        return None;
    }
    let scoring = match metric.as_str() {
        "r2_score" => "r2",
        "accuracy_score" => "accuracy",
        "mean_squared_error" => "neg_mean_squared_error",
        "mean_absolute_error" => "neg_mean_absolute_error",
        _ => return None,
    };
    Some((
        pfn.field("object")?.text().into_owned(),
        pos[0].text().into_owned(),
        Some(scoring),
    ))
}

/// Rewrites a grid-value assignment loop into `partial_dependence(...)`.
fn rewrite_partial_dependence_loop(
    for_stmt: &Node<'_>,
    init_stmt: &Node<'_>,
    assign: &Node<'_>,
    ctx: &ImpLoopCtx,
    appended: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let lhs = assign.field("left")?;
    if lhs.kind() != "subscript" || lhs.field("value")?.text() != ctx.x_copy {
        return None;
    }
    let indices = subscript_indices(&lhs);
    let feature = match indices.as_slice() {
        [col] => col.text().into_owned(),
        [slice, col] if slice.kind() == "slice" && slice.text() == ":" => col.text().into_owned(),
        _ => return None,
    };
    let est = parse_mean_predict_estimator(appended, &ctx.x_copy)?;
    let grid = for_stmt.field("right")?.text();
    Some(vec![
        Replacement {
            range: full_stmt_removal_range(source, init_stmt)?,
            text: String::new(),
        },
        Replacement {
            range: for_stmt.range(),
            text: format!(
                "{} = partial_dependence({est}, {}, [{feature}], custom_values={{{feature}: {grid}}})[\"average\"][0].tolist()",
                ctx.acc, ctx.x_orig
            ),
        },
    ])
}

/// Extracts `est` from `est.predict(x_copy).mean()` or `np.mean(est.predict(x_copy))`.
fn parse_mean_predict_estimator(expr: &Node<'_>, x_copy: &str) -> Option<String> {
    if expr.kind() != "call" {
        return None;
    }
    let func = expr.field("function")?;
    let pred_call = if func.kind() == "attribute" && func.field("attribute")?.text() == "mean" {
        let obj = func.field("object")?;
        if obj.kind() == "call" {
            obj
        } else {
            let (pos, _) = split_call_args(expr)?;
            pos.first()?.clone()
        }
    } else {
        return None;
    };
    if pred_call.kind() != "call" {
        return None;
    }
    let pfn = pred_call.field("function")?;
    let (pos, kwargs) = split_call_args(&pred_call)?;
    if pfn.kind() == "attribute"
        && matches!(
            pfn.field("attribute")?.text().as_ref(),
            "predict" | "predict_proba" | "decision_function"
        )
        && kwargs.is_empty()
        && pos.len() == 1
        && pos[0].text() == x_copy
    {
        return Some(pfn.field("object")?.text().into_owned());
    }
    None
}

/// Prefixes bare `Pipeline.fit` keyword arguments with `<last_step_name>__`.
pub(super) fn sklearn_pipeline_fit_params(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let recv = call.field("function")?.field("object")?;
    let pipe_call = if recv.kind() == "call" {
        recv
    } else if recv.kind() == "identifier" {
        let stmt = statement_around(call.clone())?;
        let (_, rhs) = find_preceding_assign(&stmt, &recv.text())?;
        rhs
    } else {
        return None;
    };
    let step_name = pipeline_last_step_name(&pipe_call)?;
    let mut edits = Vec::new();
    for arg in call_arg_nodes(&call)? {
        if arg.kind() == "keyword_argument"
            && let Some(key) = arg.field("name")
        {
            let name = key.text();
            if !name.contains("__") && !matches!(name.as_ref(), "X" | "y") {
                edits.push(Replacement {
                    range: key.range(),
                    text: format!("{step_name}__{name}"),
                });
            }
        }
    }
    Some(edits)
}

/// Resolves the final step name of a `Pipeline([...])` or `make_pipeline(...)` call.
fn pipeline_last_step_name(pipe_call: &Node<'_>) -> Option<String> {
    if pipe_call.kind() != "call" {
        return None;
    }
    let fn_name = leaf_name(&pipe_call.field("function")?)?;
    if fn_name == "Pipeline" {
        let (pos, kwargs) = split_call_args(pipe_call)?;
        let steps = pos
            .first()
            .or_else(|| kwargs.iter().find(|(k, _)| k == "steps").map(|(_, v)| v))?;
        if steps.kind() != "list" {
            return None;
        }
        let last = steps
            .named_children()
            .filter(|n| n.kind() != "comment")
            .last()?;
        if last.kind() != "tuple" {
            return None;
        }
        let name_node = last.named_children().find(|n| n.kind() != "comment")?;
        return python_string_literal(&name_node);
    }
    if fn_name == "make_pipeline" {
        let (pos, _) = split_call_args(pipe_call)?;
        if pos.is_empty() {
            return None;
        }
        let mut names = Vec::new();
        for step in &pos {
            if step.kind() != "call" {
                return None;
            }
            let lower = leaf_name(&step.field("function")?)?.to_lowercase();
            names.push(lower);
        }
        let last = names.pop()?;
        if names.contains(&last) {
            return None;
        }
        return Some(last);
    }
    None
}

/// Hoists `$V = $C(..., warm_start=True)` before a loop and uses `$V.set_params(n_estimators=$N)`.
pub(super) fn sklearn_refit_warm_start(
    matched: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let assign = if matched.kind() == "expression_statement" {
        matched.named_children().next()?
    } else {
        matched.clone()
    };
    if assign.kind() != "assignment" {
        return None;
    }
    let lhs = assign.field("left")?;
    if lhs.kind() != "identifier" {
        return None;
    }
    let var = lhs.text().into_owned();
    let rhs = assign.field("right")?;
    let (ctor, fit_args) = if rhs.kind() == "call"
        && rhs.field("function").is_some_and(|f| {
            f.kind() == "attribute" && f.field("attribute").is_some_and(|a| a.text() == "fit")
        }) {
        (
            rhs.field("function")?.field("object")?,
            Some(rhs.field("arguments")?.text().into_owned()),
        )
    } else if rhs.kind() == "call" {
        (rhs, None)
    } else {
        return None;
    };
    let for_stmt = matched.ancestors().find(|n| n.kind() == "for_statement")?;
    if value_refs_in_scope(&for_stmt.field("body")?, &var)
        .iter()
        .any(|usage| {
            usage.range() != lhs.range() && usage.parent().is_none_or(|p| p.kind() != "attribute")
        })
    {
        return None;
    }
    let loop_var = for_stmt.field("left")?.text().into_owned();
    let n_est_val = keyword_arg(&ctor, "n_estimators")?;
    if n_est_val.text() != loop_var {
        return None;
    }
    let (pos, kwargs) = split_call_args(&ctor)?;
    let mut hoisted_args = Vec::new();
    for arg in pos {
        if !value_refs_in_scope(&arg, &loop_var).is_empty() {
            return None;
        }
        hoisted_args.push(arg.text().into_owned());
    }
    hoisted_args.push("warm_start=True".to_owned());
    for (k, v) in kwargs {
        if k == "n_estimators" || k == "warm_start" {
            continue;
        }
        if !value_refs_in_scope(&v, &loop_var).is_empty() {
            return None;
        }
        hoisted_args.push(format!("{k}={}", v.text()));
    }
    let loop_indent = indent_of(source, &for_stmt)?;
    let ctor_fn = ctor.field("function")?.text();
    let in_loop = fit_args.map_or_else(
        || format!("{var}.set_params(n_estimators={loop_var})"),
        |args| format!("{var}.set_params(n_estimators={loop_var}).fit{args}"),
    );
    Some(vec![
        Replacement {
            range: for_stmt.range().start..for_stmt.range().start,
            text: format!(
                "{var} = {ctor_fn}({})\n{loop_indent}",
                hoisted_args.join(", ")
            ),
        },
        Replacement {
            range: matched.range(),
            text: in_loop,
        },
    ])
}

/// Extracts step expressions from a `Pipeline([...])` or `make_pipeline(...)` call.
fn pipeline_step_exprs<'t>(pipe_call: &Node<'t>) -> Option<Vec<Node<'t>>> {
    let fn_name = leaf_name(&pipe_call.field("function")?)?;
    if fn_name == "make_pipeline" {
        let (pos, _) = split_call_args(pipe_call)?;
        return (!pos.is_empty()).then_some(pos);
    }
    if fn_name == "Pipeline" {
        let (pos, kwargs) = split_call_args(pipe_call)?;
        let steps = pos
            .first()
            .or_else(|| kwargs.iter().find(|(k, _)| k == "steps").map(|(_, v)| v))?;
        if steps.kind() != "list" {
            return None;
        }
        let mut out = Vec::new();
        for item in steps.named_children().filter(|n| n.kind() != "comment") {
            if item.kind() != "tuple" {
                return None;
            }
            let elems: Vec<Node<'_>> = item
                .named_children()
                .filter(|n| n.kind() != "comment")
                .collect();
            if elems.len() != 2 {
                return None;
            }
            out.push(elems[1].clone());
        }
        return (!out.is_empty()).then_some(out);
    }
    None
}

/// Enables metadata routing and adds `.set_fit_request(sample_weight=...)` for TTR over Pipeline.
pub(super) fn sklearn_target_pipeline_weight(
    matched: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let stmt = statement_around(call.clone())?;
    let indent = indent_of(source, &stmt)?;
    let ttr_obj = call.field("function")?.field("object")?;
    let (ttr_call, inline) = if ttr_obj.kind() == "call" {
        (ttr_obj, true)
    } else if ttr_obj.kind() == "identifier" {
        let (_, rhs) = find_preceding_assign(&stmt, &ttr_obj.text())?;
        (rhs, false)
    } else {
        return None;
    };
    let pipe_call = ttr_call.dfs().find(|n| {
        n.kind() == "call"
            && n.field("function")
                .and_then(|f| leaf_name(&f))
                .is_some_and(|name| matches!(name.as_str(), "Pipeline" | "make_pipeline"))
    })?;
    let steps = pipeline_step_exprs(&pipe_call)?;
    let last_idx = steps.len().checked_sub(1)?;
    let mut step_edits = Vec::new();
    for (idx, step) in steps.iter().enumerate() {
        if step.kind() == "string"
            || (step.kind() == "call"
                && step
                    .field("function")
                    .and_then(|f| leaf_name(&f))
                    .is_some_and(|n| n == "set_fit_request"))
        {
            continue;
        }
        let flag = if idx == last_idx { "True" } else { "False" };
        step_edits.push((
            step.range().end..step.range().end,
            format!(".set_fit_request(sample_weight={flag})"),
        ));
    }
    step_edits.sort_by_key(|(r, _)| r.start);
    if inline {
        let updated_stmt = replace_ranges(source, stmt.range(), &step_edits);
        let wrapped = format!(
            "with sklearn.config_context(enable_metadata_routing=True):\n{indent}{}",
            indent_block_text(&updated_stmt)
        );
        return Some(vec![Replacement {
            range: stmt.range(),
            text: wrapped,
        }]);
    }
    let mut edits: Vec<Replacement> = step_edits
        .into_iter()
        .map(|(range, text)| Replacement { range, text })
        .collect();
    edits.push(Replacement {
        range: stmt.range(),
        text: format!(
            "with sklearn.config_context(enable_metadata_routing=True):\n{indent}{}",
            indent_block_text(&stmt.text())
        ),
    });
    Some(edits)
}

/// Wraps single-use scaled/log target + `reg.fit(X, v)` in `TransformedTargetRegressor`.
pub(super) fn sklearn_scaled_target_wrap(
    matched: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let assign = if matched.kind() == "expression_statement" {
        matched.named_children().next()?
    } else {
        matched.clone()
    };
    if assign.kind() != "assignment" {
        return None;
    }
    let lhs = assign.field("left")?;
    let rhs = assign.field("right")?;
    if lhs.kind() != "identifier" || rhs.kind() != "call" {
        return None;
    }
    let var = lhs.text().into_owned();
    let assign_stmt = statement_around(assign)?;
    let scope = enclosing_def_or_class(&assign_stmt).unwrap_or_else(|| assign_stmt.root().root());
    scope_allows_rewrite(&scope)?;
    if value_refs_in_scope(&scope, &var).len() != 2 {
        return None;
    }
    let (raw_y, ttr_extra) = parse_target_transform_rhs(&rhs)?;
    let (fit_call, y_arg) = find_following_fit_with_y(&assign_stmt, &var)?;
    let reg = fit_call.field("function")?.field("object")?;
    if reg.kind() == "identifier"
        && value_refs_in_scope(&scope, &reg.text())
            .iter()
            .any(|usage| usage.range().start >= fit_call.range().end)
    {
        return None;
    }
    Some(vec![
        Replacement {
            range: full_stmt_removal_range(source, &assign_stmt)?,
            text: String::new(),
        },
        Replacement {
            range: reg.range(),
            text: format!(
                "TransformedTargetRegressor(regressor={}, {ttr_extra})",
                reg.text()
            ),
        },
        Replacement {
            range: y_arg.range(),
            text: raw_y,
        },
    ])
}

/// Parses `np.log(y)`, `np.log1p(y)`, or `scaler.fit_transform(y[.reshape(...)])`.
fn parse_target_transform_rhs(rhs: &Node<'_>) -> Option<(String, String)> {
    let func = rhs.field("function")?;
    let fn_leaf = leaf_name(&func)?;
    let (pos, kwargs) = split_call_args(rhs)?;
    if !kwargs.is_empty() || pos.len() != 1 {
        return None;
    }
    if matches!(fn_leaf.as_str(), "log" | "log1p") {
        let inv_leaf = if fn_leaf == "log1p" { "expm1" } else { "exp" };
        let inv_fn = if func.kind() == "attribute" {
            format!("{}.{inv_leaf}", func.field("object")?.text())
        } else {
            inv_leaf.to_owned()
        };
        return Some((
            pos[0].text().into_owned(),
            format!("func={}, inverse_func={inv_fn}", func.text()),
        ));
    }
    if fn_leaf == "fit_transform" && func.kind() == "attribute" {
        let scaler = func.field("object")?.text();
        let raw_y = if pos[0].kind() == "call"
            && pos[0].field("function").is_some_and(|f| {
                f.kind() == "attribute"
                    && f.field("attribute").is_some_and(|a| a.text() == "reshape")
            }) {
            pos[0]
                .field("function")?
                .field("object")?
                .text()
                .into_owned()
        } else {
            pos[0].text().into_owned()
        };
        return Some((raw_y, format!("transformer={scaler}")));
    }
    None
}

/// Finds a following `reg.fit(X, var)` call consuming `var` as its target argument.
fn find_following_fit_with_y<'t>(
    assign_stmt: &Node<'t>,
    var: &str,
) -> Option<(Node<'t>, Node<'t>)> {
    for next in assign_stmt.next_all() {
        for call in next.dfs().filter(|n| n.kind() == "call") {
            let Some(func) = call.field("function") else {
                continue;
            };
            if func.kind() != "attribute"
                || func.field("attribute").is_none_or(|a| a.text() != "fit")
            {
                continue;
            }
            let Some((pos, kwargs)) = split_call_args(&call) else {
                continue;
            };
            let y_arg = pos.get(1).cloned().or_else(|| {
                kwargs
                    .iter()
                    .find(|(k, _)| k == "y")
                    .map(|(_, v)| v.clone())
            });
            if let Some(y_node) = y_arg
                && y_node.kind() == "identifier"
                && y_node.text() == var
            {
                return Some((call, y_node));
            }
        }
    }
    None
}

/// Rewrites `RegressionOutlierDetector(..., column="y")` + `.fit(frame)` to positional column + `.to_numpy()`.
pub(super) fn sklego_regression_outlier_pos(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let (pos, _) = split_call_args(&call)?;
    let (col_range, col_text, is_kw) = if let Some(val) = keyword_arg(&call, "column")
        && val.kind() == "string"
    {
        (val.range(), val.text().into_owned(), true)
    } else if let Some(arg) = pos.get(1)
        && arg.kind() == "string"
    {
        (arg.range(), arg.text().into_owned(), false)
    } else {
        return None;
    };
    let frame_arg = find_outlier_fit_frame(&call)?;
    if frame_arg.kind() != "identifier" {
        return None;
    }
    let frame = frame_arg.text();
    let col_repl = if is_kw {
        format!("{frame}.columns.get_loc({col_text})")
    } else {
        format!("column={frame}.columns.get_loc({col_text})")
    };
    Some(vec![
        Replacement {
            range: col_range,
            text: col_repl,
        },
        Replacement {
            range: frame_arg.range(),
            text: format!("{frame}.to_numpy()"),
        },
    ])
}

/// Locates the `$FRAME` argument of a chained or local `.fit($FRAME)` / `.fit_predict($FRAME)` call.
fn find_outlier_fit_frame<'t>(ctor: &Node<'t>) -> Option<Node<'t>> {
    if let Some(attr) = ctor.parent()
        && attr.kind() == "attribute"
        && attr
            .field("attribute")
            .is_some_and(|a| matches!(a.text().as_ref(), "fit" | "fit_predict"))
        && let Some(fit_call) = attr.parent()
        && fit_call.kind() == "call"
    {
        let (pos, _) = split_call_args(&fit_call)?;
        return pos.into_iter().next();
    }
    let stmt = statement_around(ctor.clone())?;
    let (lhs, rhs) = split_assign_stmt(&stmt)?;
    if lhs.kind() != "identifier" || rhs.range() != ctor.range() {
        return None;
    }
    let det_var = lhs.text();
    for next in stmt.next_all() {
        for call in next.dfs().filter(|n| n.kind() == "call") {
            let Some(func) = call.field("function") else {
                continue;
            };
            if func.kind() == "attribute"
                && func.field("object").is_some_and(|o| o.text() == det_var)
                && func
                    .field("attribute")
                    .is_some_and(|a| matches!(a.text().as_ref(), "fit" | "fit_predict"))
                && let Some((pos, _)) = split_call_args(&call)
                && let Some(arg) = pos.into_iter().next()
            {
                return Some(arg);
            }
        }
    }
    None
}

/// Rewrites sklego column/type selectors inside a pipeline to `ColumnTransformer(..., verbose_feature_names_out=False)`.
pub(super) fn sklego_selector_to_column_transformer(
    matched: &Node<'_>,
) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let mut recv = call.field("function")?.field("object")?;
    if recv.kind() == "call"
        && recv.field("function").is_some_and(|f| {
            f.kind() == "attribute" && f.field("attribute").is_some_and(|a| a.text() == "fit")
        })
    {
        recv = recv.field("function")?.field("object")?;
    }
    let pipe_call = if recv.kind() == "call" {
        recv
    } else if recv.kind() == "identifier" {
        let stmt = statement_around(call)?;
        let (_, rhs) = find_preceding_assign(&stmt, &recv.text())?;
        rhs
    } else {
        return None;
    };
    let mut edits = Vec::new();
    for sub in pipe_call.dfs().filter(|n| n.kind() == "call") {
        if let Some(repl) = rewrite_sklego_selector_call(&sub) {
            edits.push(Replacement {
                range: sub.range(),
                text: repl,
            });
        }
    }
    Some(edits)
}

/// Converts a single `ColumnSelector`, `ColumnDropper`, `TypeSelector`, or `PandasTypeSelector` call.
fn rewrite_sklego_selector_call(call: &Node<'_>) -> Option<String> {
    let cls = leaf_name(&call.field("function")?)?;
    let (pos, kwargs) = split_call_args(call)?;
    match cls.as_str() {
        "ColumnSelector" => {
            let selected_cols = pos
                .first()
                .or_else(|| kwargs.iter().find(|(k, _)| k == "columns").map(|(_, v)| v))?;
            Some(format!(
                "ColumnTransformer([(\"select\", \"passthrough\", {})], remainder=\"drop\", verbose_feature_names_out=False)",
                selected_cols.text()
            ))
        }
        "ColumnDropper" => {
            let dropped_cols = pos
                .first()
                .or_else(|| kwargs.iter().find(|(k, _)| k == "columns").map(|(_, v)| v))?;
            Some(format!(
                "ColumnTransformer([(\"drop\", \"drop\", {})], remainder=\"passthrough\", verbose_feature_names_out=False)",
                dropped_cols.text()
            ))
        }
        "TypeSelector" | "PandasTypeSelector" => {
            let mut parts = Vec::new();
            if let Some(inc) = pos.first().or_else(|| {
                kwargs
                    .iter()
                    .find(|(k, _)| k == "include" || k == "dtype")
                    .map(|(_, v)| v)
            }) {
                parts.push(format!("dtype_include={}", inc.text()));
            }
            if let Some(exc) = kwargs.iter().find(|(k, _)| k == "exclude").map(|(_, v)| v) {
                parts.push(format!("dtype_exclude={}", exc.text()));
            }
            if parts.is_empty() {
                return None;
            }
            Some(format!(
                "ColumnTransformer([(\"select\", \"passthrough\", make_column_selector({}))], remainder=\"drop\", verbose_feature_names_out=False)",
                parts.join(", ")
            ))
        }
        _ => None,
    }
}

/// Moves removed `XGBoost` `.fit()` kwargs (`eval_metric`, `early_stopping_rounds`, `callbacks`) to ctor or `.set_params()`.
pub(super) fn xgboost_move_fit_keywords(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let args_node = call.field("arguments")?;
    let items = call_arg_nodes(&call)?;
    let mut moved = Vec::new();
    let mut kept = Vec::new();
    for item in items {
        if item.kind() == "keyword_argument"
            && let Some(name_node) = item.field("name")
            && matches!(
                name_node.text().as_ref(),
                "eval_metric" | "early_stopping_rounds" | "callbacks"
            )
        {
            moved.push((
                name_node.text().into_owned(),
                item.field("value")?.text().into_owned(),
            ));
        } else {
            kept.push(item.text().into_owned());
        }
    }
    if moved.is_empty() {
        return None;
    }
    let obj = call.field("function")?.field("object")?;
    let moved_str = moved
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(", ");
    let new_fit_args = format!("({})", kept.join(", "));
    if obj.kind() == "call"
        && obj
            .field("function")
            .and_then(|f| leaf_name(&f))
            .is_some_and(|n| {
                matches!(
                    n.as_str(),
                    "XGBClassifier"
                        | "XGBRegressor"
                        | "XGBRanker"
                        | "XGBRFClassifier"
                        | "XGBRFRegressor"
                        | "XGBModel"
                )
            })
        && let Some((ctor_pos, ctor_kw)) = split_call_args(&obj)
        && !moved
            .iter()
            .any(|(k, _)| ctor_kw.iter().any(|(ck, _)| ck == k))
    {
        let mut all_ctor_args: Vec<String> =
            ctor_pos.iter().map(|a| a.text().into_owned()).collect();
        for (k, v) in ctor_kw {
            all_ctor_args.push(format!("{k}={}", v.text()));
        }
        all_ctor_args.push(moved_str);
        return Some(vec![
            Replacement {
                range: obj.field("arguments")?.range(),
                text: format!("({})", all_ctor_args.join(", ")),
            },
            Replacement {
                range: args_node.range(),
                text: new_fit_args,
            },
        ]);
    }
    Some(vec![
        Replacement {
            range: obj.range().end..obj.range().end,
            text: format!(".set_params({moved_str})"),
        },
        Replacement {
            range: args_node.range(),
            text: new_fit_args,
        },
    ])
}

/// Inserts `.shift(1)` before ungrouped integer `.rolling(N)` or `closed="left"` on time-offset windows.
pub(super) fn feature_eng_rolling_shift(
    matched: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    if keyword_arg(&call, "closed")
        .and_then(|v| python_string_literal(&v))
        .is_some_and(|s| s == "left")
    {
        return None;
    }
    let obj = call.field("function")?.field("object")?;
    if obj.kind() == "call"
        && obj
            .field("function")
            .and_then(|f| leaf_name(&f))
            .is_some_and(|n| n == "shift")
    {
        return None;
    }
    let (pos, _) = split_call_args(&call)?;
    let window = keyword_arg(&call, "window").or_else(|| pos.first().cloned())?;
    let is_time_offset = window.kind() == "string"
        || (window.kind() == "call"
            && window
                .field("function")
                .and_then(|f| leaf_name(&f))
                .is_some_and(|n| matches!(n.as_str(), "Timedelta" | "DateOffset" | "timedelta")));
    if is_time_offset {
        let edit = if keyword_arg(&call, "closed").is_some() {
            replace_kwarg_value(&call, "closed", "\"left\"")?
        } else {
            insert_kwarg(&call, source, "closed", "\"left\"")?
        };
        return Some(vec![edit]);
    }
    if window.kind() != "integer" || is_grouped_expr(&obj) {
        return None;
    }
    Some(vec![Replacement {
        range: obj.range().end..obj.range().end,
        text: ".shift(1)".to_owned(),
    }])
}

/// Checks whether `expr` is a direct `groupby(...)` or `groupby(...)[col]` expression.
fn is_grouped_expr(expr: &Node<'_>) -> bool {
    let base = if expr.kind() == "subscript" {
        let Some(val) = expr.field("value") else {
            return false;
        };
        val
    } else {
        expr.clone()
    };
    base.kind() == "call"
        && base
            .field("function")
            .and_then(|f| leaf_name(&f))
            .is_some_and(|n| n == "groupby")
}

/// Sets `shuffle=False` on `train_test_split(...)` or rewrites `KFold(..., shuffle=True)` to `TimeSeriesSplit`.
pub(super) fn time_series_random_split(
    matched: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let func = call.field("function")?;
    let fn_leaf = leaf_name(&func)?;
    if fn_leaf == "train_test_split" {
        let (_, kwargs) = split_call_args(&call)?;
        if find_kw(&kwargs, "stratify").is_some_and(|value| value.kind() != "none") {
            return None;
        }
        if let Some(val) = keyword_arg(&call, "shuffle") {
            if val.kind() == "false" {
                return None;
            }
            return Some(vec![replace_kwarg_value(&call, "shuffle", "False")?]);
        }
        return Some(vec![insert_kwarg(&call, source, "shuffle", "False")?]);
    }
    if fn_leaf == "KFold" {
        let (pos, kwargs) = split_call_args(&call)?;
        if pos.len() > 1 {
            return None;
        }
        let mut n_splits: Option<String> = pos.first().map(|a| a.text().into_owned());
        let mut has_shuffle_true = false;
        for (k, v) in kwargs {
            match k.as_str() {
                "n_splits" => n_splits = Some(v.text().into_owned()),
                "shuffle" if v.kind() == "true" => has_shuffle_true = true,
                "random_state" => {}
                _ => return None,
            }
        }
        if !has_shuffle_true {
            return None;
        }
        let ts_fn = if func.kind() == "attribute" {
            format!("{}.TimeSeriesSplit", func.field("object")?.text())
        } else {
            "TimeSeriesSplit".to_owned()
        };
        let arg = n_splits.map_or_else(String::new, |n| format!("n_splits={n}"));
        return Some(vec![Replacement {
            range: call.range(),
            text: format!("{ts_fn}({arg})"),
        }]);
    }
    None
}

fn find_walk_forward_sizes<'t>(call: &Node<'t>, cv_expr: &Node<'t>) -> Option<(String, String)> {
    let wf_call = if cv_expr.kind() == "call" {
        cv_expr.clone()
    } else if cv_expr.kind() == "identifier" {
        let name = cv_expr.text();
        let scope = call
            .ancestors()
            .find(|a| matches!(a.kind().as_ref(), "function_definition" | "module"))?;
        let mut assignments = scope.dfs().filter(|n| {
            n.kind() == "assignment"
                && n.range().end <= call.range().start
                && n.field("left").is_some_and(|l| l.text() == name)
        });
        let assign = assignments.next()?;
        if assignments.next().is_some() {
            return None;
        }
        assign.field("right").filter(|r| r.kind() == "call")?
    } else {
        return None;
    };
    if leaf_name(&wf_call.field("function")?).as_deref() != Some("WalkForward") {
        return None;
    }
    let (pos, kwargs) = split_call_args(&wf_call)?;
    let test_size = find_kw(&kwargs, "test_size")
        .or_else(|| pos.first())?
        .text()
        .into_owned();
    let train_size = find_kw(&kwargs, "train_size")
        .or_else(|| pos.get(1))?
        .text()
        .into_owned();
    Some((train_size, test_size))
}

pub(super) fn skfolio_grid_to_online(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let (pos, kwargs) = split_call_args(&call)?;
    let estimator = find_kw(&kwargs, "estimator").or_else(|| pos.first())?;
    let param_grid = find_kw(&kwargs, "param_grid").or_else(|| pos.get(1))?;
    let cv_expr = find_kw(&kwargs, "cv")?;
    let (warmup_size, test_size) = find_walk_forward_sizes(&call, cv_expr)?;
    Some(vec![Replacement {
        range: call.range(),
        text: format!(
            "OnlineGridSearch({}, {}, warmup_size={warmup_size}, test_size={test_size})",
            estimator.text(),
            param_grid.text()
        ),
    }])
}

pub(super) fn sklego_dict_mapper_to_func(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let (pos, kwargs) = split_call_args(&call)?;
    let mapper = find_kw(&kwargs, "mapper").or_else(|| pos.first())?;
    let default = find_kw(&kwargs, "default").or_else(|| pos.get(1));
    let body = match default {
        Some(def) => format!("df.replace({}).fillna({})", mapper.text(), def.text()),
        None => format!("df.replace({})", mapper.text()),
    };
    Some(vec![Replacement {
        range: call.range(),
        text: format!("FunctionTransformer(lambda df: {body})"),
    }])
}
