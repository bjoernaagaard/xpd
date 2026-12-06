//! Structural Tier 1 rewrites for Python rules that need AST context beyond a single call edit.

use std::ops::Range;

use ast_grep_core::{NodeMatch, tree_sitter::StrDoc};
use ast_grep_language::SupportLang;
use serde::Deserialize;

use super::call_edit::{insert_kwarg, replace_kwarg_value, target_call};
use super::scope::{enclosing_scope, fresh_name, indent_of, scope_allows_rewrite};
use crate::names::{
    FileIndex, import_binding, imported_at, is_bound, is_identifier_named, is_parameter_name,
    statement_around,
};
use crate::syntax::{Node, keyword_arg, string_literal};
use crate::text_edit::Replacement;

/// Tier 1 structural fix operation selected by rule metadata.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Tier1Fix {
    DeleteOrPassStatement,
    ShapLinearMasker,
    SkrubChooseLogLow,
    StatsmodelsOlsToWls,
    TslearnPerTimeseries,
    ChainPrecedingPandasOutput,
    MlforecastKnownInverse,
    ModelDiagKnownFunctional,
    PandasMergeLeftAnti,
    ArchRescaledUnits,
    ArchInsertCompute,
    DspyConfigureToContext,
    EbmZeroInteractions,
    MapieCollapsePredictInterval,
    NormalizeNumpyAlias,
    PlotlySentenceCaseTitle,
    PymooSeedMinimize,
    PythonPerfCounter,
    UnaliasImport,
    DataclassToNamedTuple,
    SetdefaultToDefaultdict,
    QuantilePercentToFraction,
    ScipyDropUnknownOption,
    SklegoSplinePositive,
    SkrubEvenMinhashComponents,
    StatsforecastAddFitted,
    XgboostQuantileRef,
    XgboostFreshEarlyStopping,
}

/// Applies a [`Tier1Fix`] to `matched`, returning sorted non-overlapping source replacements.
pub(crate) fn apply(
    spec: Tier1Fix,
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    match spec {
        Tier1Fix::DeleteOrPassStatement => delete_or_pass_statement(matched, source),
        Tier1Fix::ShapLinearMasker => shap_linear_masker(matched, source),
        Tier1Fix::SkrubChooseLogLow => skrub_choose_log_low(matched),
        Tier1Fix::StatsmodelsOlsToWls => statsmodels_ols_to_wls(matched),
        Tier1Fix::TslearnPerTimeseries => tslearn_per_timeseries(matched, source),
        Tier1Fix::ChainPrecedingPandasOutput => chain_preceding_pandas_output(matched),
        Tier1Fix::MlforecastKnownInverse => mlforecast_known_inverse(matched, source, index),
        Tier1Fix::ModelDiagKnownFunctional => model_diag_known_functional(matched, source),
        Tier1Fix::PandasMergeLeftAnti => pandas_merge_left_anti(matched, source),
        Tier1Fix::ArchRescaledUnits => arch_rescaled_units(matched),
        Tier1Fix::ArchInsertCompute => arch_insert_compute(matched, source, index),
        Tier1Fix::DspyConfigureToContext => dspy_configure_to_context(matched, source, index),
        Tier1Fix::EbmZeroInteractions => ebm_zero_interactions(matched, source),
        Tier1Fix::MapieCollapsePredictInterval => mapie_collapse_predict_interval(matched, source),
        Tier1Fix::NormalizeNumpyAlias => normalize_numpy_alias(matched, index),
        Tier1Fix::PlotlySentenceCaseTitle => plotly_sentence_case_title(matched),
        Tier1Fix::PymooSeedMinimize => pymoo_seed_minimize(matched, source),
        Tier1Fix::PythonPerfCounter => python_perf_counter(matched),
        Tier1Fix::UnaliasImport => unalias_import(matched, index),
        Tier1Fix::DataclassToNamedTuple => dataclass_to_namedtuple(matched, source, index),
        Tier1Fix::SetdefaultToDefaultdict => setdefault_to_defaultdict(matched),
        Tier1Fix::QuantilePercentToFraction => quantile_percent_to_fraction(matched),
        Tier1Fix::ScipyDropUnknownOption => scipy_drop_unknown_option(matched, source),
        Tier1Fix::SklegoSplinePositive => sklego_spline_positive(matched, source),
        Tier1Fix::SkrubEvenMinhashComponents => skrub_even_minhash_components(matched),
        Tier1Fix::StatsforecastAddFitted => statsforecast_add_fitted(matched, source),
        Tier1Fix::XgboostQuantileRef => xgboost_quantile_ref(matched, source),
        Tier1Fix::XgboostFreshEarlyStopping => xgboost_fresh_early_stopping(matched, source),
    }
}

/// Validates, sorts, and returns non-overlapping replacements, or `None` if empty or overlapping.
fn finalize(mut edits: Vec<Replacement>) -> Option<Vec<Replacement>> {
    if edits.is_empty() {
        return None;
    }
    edits.sort_by_key(|edit| (edit.range.start, edit.range.end));
    if edits
        .windows(2)
        .any(|pair| pair[0].range.end > pair[1].range.start)
    {
        return None;
    }
    Some(edits)
}

/// Returns all non-comment named children of `node`.
fn non_comment_children<'t>(node: &Node<'t>) -> Vec<Node<'t>> {
    node.named_children()
        .filter(|child| child.kind() != "comment")
        .collect()
}

/// Returns leading positional arguments before keywords or splats.
fn positional_args<'s, 'n>(items: &'s [Node<'n>]) -> Vec<&'s Node<'n>> {
    items
        .iter()
        .take_while(|node| {
            !matches!(
                node.kind().as_ref(),
                "keyword_argument" | "list_splat" | "dictionary_splat"
            )
        })
        .collect()
}

/// Extracts the leaf symbol name of a `call` node's callee.
fn callee_leaf(call: &Node<'_>) -> Option<String> {
    let func = call.field("function")?;
    match func.kind().as_ref() {
        "identifier" => Some(func.text().into_owned()),
        "attribute" => Some(func.field("attribute")?.text().into_owned()),
        _ => None,
    }
}

/// Upserts keyword argument `name=value` into `call`.
fn upsert_kwarg(call: &Node<'_>, source: &str, name: &str, value: &str) -> Option<Replacement> {
    if keyword_arg(call, name).is_some() {
        replace_kwarg_value(call, name, value)
    } else {
        insert_kwarg(call, source, name, value)
    }
}

/// Deletes `statement`'s full line, or replaces it with `pass` if it is the sole statement in a block.
fn delete_statement_or_pass(statement: &Node<'_>, source: &str) -> Option<Replacement> {
    let parent = statement.parent()?;
    if parent.kind() == "block" {
        let count = parent
            .named_children()
            .filter(|child| child.kind() != "comment")
            .count();
        if count <= 1 {
            return Some(Replacement {
                range: statement.range(),
                text: "pass".to_owned(),
            });
        }
    }
    delete_full_line(statement, source)
}

/// Deletes the full source line containing `node` when nothing else shares the line except a comment.
fn delete_full_line(node: &Node<'_>, source: &str) -> Option<Replacement> {
    let start = node.range().start;
    let end = node.range().end;
    let line_start = source[..start].rfind('\n').map_or(0, |pos| pos + 1);
    if !source[line_start..start]
        .bytes()
        .all(|byte| byte == b' ' || byte == b'\t')
    {
        return None;
    }
    let rest = &source[end..];
    if let Some(newline) = rest.find('\n') {
        let tail = &rest[..newline];
        if !tail.trim().is_empty() && !tail.trim_start().starts_with('#') {
            return None;
        }
        return Some(Replacement {
            range: line_start..end + newline + 1,
            text: String::new(),
        });
    }
    if !rest.trim().is_empty() && !rest.trim_start().starts_with('#') {
        return None;
    }
    let delete_start = line_start.saturating_sub(1);
    Some(Replacement {
        range: delete_start..source.len(),
        text: String::new(),
    })
}

/// Deletes a contiguous slice `first..=last` of items from a delimited container such as `(...)` or `{...}`.
fn delete_delimited_span(
    container: &Node<'_>,
    items: &[Node<'_>],
    first: usize,
    last: usize,
    source: &str,
) -> Option<Replacement> {
    let first_range = items.get(first)?.range();
    let last_range = items.get(last)?.range();
    let container_range = container.range();
    let close = container_range.end.checked_sub(1)?;
    if first == 0 && last + 1 == items.len() {
        let open = container_range.start.checked_add(1)?;
        if source[open..close].contains('#') {
            return None;
        }
        return Some(Replacement {
            range: open..close,
            text: String::new(),
        });
    }
    if let Some(next_item) = items.get(last + 1) {
        let next_start = next_item.range().start;
        if source[first_range.start..next_start].contains('#') {
            return None;
        }
        return Some(Replacement {
            range: first_range.start..next_start,
            text: String::new(),
        });
    }
    let prev_end = items.get(first.checked_sub(1)?)?.range().end;
    let between = &source[prev_end..first_range.start];
    if between.contains('#') || source[first_range.start..last_range.end].contains('#') {
        return None;
    }
    let comma = between.find(',')?;
    let tail = &source[last_range.end..close];
    let end = if let Some(trailing) = tail.find(',')
        && !tail[..trailing].contains('#')
    {
        last_range.end + trailing + 1
    } else {
        last_range.end
    };
    let start = if source[container_range].contains('\n') && tail.contains(',') {
        prev_end + comma + 1
    } else {
        prev_end + comma
    };
    Some(Replacement {
        range: start..end,
        text: String::new(),
    })
}

/// Finds the nearest earlier plain assignment `name = ...` visible before `statement` in the same scope.
fn find_binding_in_scope<'t>(statement: &Node<'t>, name: &str) -> Option<(Node<'t>, Node<'t>)> {
    let mut current = statement.clone();
    loop {
        for earlier in current.prev_all() {
            if earlier.kind() == "comment" {
                continue;
            }
            if earlier.kind() == "expression_statement" {
                let matched_assign = earlier.named_children().next().filter(|assign| {
                    assign.kind() == "assignment"
                        && assign
                            .field("left")
                            .is_some_and(|left| is_identifier_named(&left, name))
                });
                if let Some(assign) = matched_assign {
                    return Some((earlier, assign));
                }
            }
            if earlier
                .dfs()
                .any(|node| is_identifier_named(&node, name) && is_bound(&node))
            {
                return None;
            }
        }
        let parent_block = current.parent()?;
        let owner = parent_block.parent()?;
        if matches!(
            owner.kind().as_ref(),
            "function_definition" | "class_definition" | "module"
        ) {
            return None;
        }
        current = statement_around(owner)?;
    }
}

/// Walks chained method calls back to the root constructor call whose leaf matches `predicate`.
fn unwrap_chained_call<'t>(node: &Node<'t>, predicate: impl Fn(&str) -> bool) -> Option<Node<'t>> {
    let mut current = node.clone();
    loop {
        if current.kind() != "call" {
            return None;
        }
        if callee_leaf(&current).is_some_and(|leaf| predicate(&leaf)) {
            return Some(current);
        }
        let func = current.field("function")?;
        if func.kind() != "attribute" {
            return None;
        }
        current = func.field("object")?;
    }
}

/// Re-indents a multi-line snippet from `from_indent` to `to_indent`, keeping line 0 unindented.
fn reindent_snippet(text: &str, from_indent: &str, to_indent: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (idx, line) in text.split('\n').enumerate() {
        if idx == 0 {
            out.push_str(line);
            continue;
        }
        out.push('\n');
        if line.trim().is_empty() {
            continue;
        }
        let stripped = line.strip_prefix(from_indent).unwrap_or(line);
        out.push_str(to_indent);
        out.push_str(stripped);
    }
    out
}

/// Checks whether `ident` stands in a non-variable position such as an attribute or keyword name.
fn is_non_var_identifier(ident: &Node<'_>) -> bool {
    let Some(parent) = ident.parent() else {
        return false;
    };
    match parent.kind().as_ref() {
        "attribute" => parent
            .field("attribute")
            .is_some_and(|attr| attr.range() == ident.range()),
        "keyword_argument" => parent
            .field("name")
            .is_some_and(|name| name.range() == ident.range()),
        "dotted_name" => {
            parent.parent().is_some_and(|grand| {
                matches!(
                    grand.kind().as_ref(),
                    "aliased_import" | "import_statement" | "import_from_statement"
                )
            }) && !is_bound(ident)
        }
        _ => false,
    }
}

/// Returns whether `node` lies inside an expression that evaluates conditionally or repeatedly inside `stmt`.
fn inside_deferred_expr(node: &Node<'_>, stmt: &Node<'_>) -> bool {
    node.ancestors()
        .take_while(|ancestor| ancestor.range() != stmt.range())
        .any(|ancestor| {
            matches!(
                ancestor.kind().as_ref(),
                "lambda"
                    | "list_comprehension"
                    | "dictionary_comprehension"
                    | "set_comprehension"
                    | "generator_expression"
                    | "conditional_expression"
                    | "boolean_operator"
            )
        })
}

/// Fix 1: Deletes a standalone `has_terminated = False` statement or replaces it with `pass`.
fn delete_or_pass_statement(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    if matched.kind() != "assignment" {
        return None;
    }
    if matched
        .field("right")
        .is_some_and(|rhs| rhs.kind() == "assignment")
    {
        return None;
    }
    let parent = matched.parent()?;
    if parent.kind() != "expression_statement" {
        return None;
    }
    finalize(vec![delete_statement_or_pass(&parent, source)?])
}

/// Fix 2: Wraps `LinearExplainer`'s masker argument with `shap.maskers.Independent(...)` and drops deprecated kwargs.
fn shap_linear_masker(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let args = call.field("arguments")?;
    if args.kind() != "argument_list" {
        return None;
    }
    let items = non_comment_children(&args);
    let mut delete_indices: Vec<usize> = items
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
    delete_indices.sort_unstable();
    delete_indices.dedup();
    let mut edits = Vec::new();
    let pos = positional_args(&items);
    let has_list_splat = items.iter().any(|item| item.kind() == "list_splat");
    if let Some(masker_val) = keyword_arg(&call, "masker") {
        if !masker_val.text().contains("maskers.") {
            edits.push(Replacement {
                range: masker_val.range(),
                text: format!("shap.maskers.Independent({})", masker_val.text()),
            });
        }
    } else if !has_list_splat && let Some(pos_arg) = pos.get(1).copied() {
        if !pos_arg.text().contains("maskers.") {
            edits.push(Replacement {
                range: pos_arg.range(),
                text: format!("shap.maskers.Independent({})", pos_arg.text()),
            });
        }
    } else {
        return None;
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
    finalize(edits)
}

/// Fix 3: Replaces non-positive `low` bounds in `skrub.choose_float` (`1e-4`) and `choose_int` (`1`).
fn skrub_choose_log_low(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let replacement = match callee_leaf(&call)?.as_str() {
        "choose_float" => "1e-4",
        "choose_int" => "1",
        _ => return None,
    };
    if keyword_arg(&call, "low").is_some() {
        return finalize(vec![replace_kwarg_value(&call, "low", replacement)?]);
    }
    let args = call.field("arguments")?;
    let items = non_comment_children(&args);
    let first = positional_args(&items).first().copied()?;
    if first.text() == replacement {
        return None;
    }
    finalize(vec![Replacement {
        range: first.range(),
        text: replacement.to_owned(),
    }])
}

/// Fix 4: Rewrites `statsmodels` `OLS`/`ols` (including `.from_formula`) to `WLS`/`wls`.
fn statsmodels_ols_to_wls(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let func = call.field("function")?;
    let edit = match func.kind().as_ref() {
        "identifier" => match func.text().as_ref() {
            "OLS" => Replacement {
                range: func.range(),
                text: "WLS".to_owned(),
            },
            "ols" => Replacement {
                range: func.range(),
                text: "wls".to_owned(),
            },
            _ => return None,
        },
        "attribute" => {
            let attr = func.field("attribute")?;
            match attr.text().as_ref() {
                "OLS" => Replacement {
                    range: attr.range(),
                    text: "WLS".to_owned(),
                },
                "ols" => Replacement {
                    range: attr.range(),
                    text: "wls".to_owned(),
                },
                "from_formula" => {
                    let obj = func.field("object")?;
                    match obj.kind().as_ref() {
                        "identifier" if obj.text() == "OLS" => Replacement {
                            range: obj.range(),
                            text: "WLS".to_owned(),
                        },
                        "attribute" => {
                            let inner = obj.field("attribute")?;
                            let target = match inner.text().as_ref() {
                                "OLS" => "WLS",
                                "ols" => "wls",
                                _ => return None,
                            };
                            Replacement {
                                range: inner.range(),
                                text: target.to_owned(),
                            }
                        }
                        _ => return None,
                    }
                }
                _ => return None,
            }
        }
        _ => return None,
    };
    finalize(vec![edit])
}

/// Returns whether `leaf` names a `tslearn` scaler affected by `per_timeseries`.
fn is_tslearn_scaler(leaf: &str) -> bool {
    matches!(
        leaf,
        "TimeSeriesScalerMinMax" | "TimeSeriesScalerMeanVariance"
    )
}

/// Fix 5: Sets `per_timeseries=False` on a chained or previously bound `tslearn` scaler constructor.
fn tslearn_per_timeseries(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    if callee_leaf(&call).is_some_and(|leaf| is_tslearn_scaler(&leaf)) {
        return finalize(vec![upsert_kwarg(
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
    finalize(vec![upsert_kwarg(
        &ctor,
        source,
        "per_timeseries",
        "False",
    )?])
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

/// Fix 6: Chains `.set_output(transform="pandas")` onto preceding array steps in a pipeline.
fn chain_preceding_pandas_output(matched: &Node<'_>) -> Option<Vec<Replacement>> {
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
    finalize(edits)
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

/// Fix 7: Adds `inverse_func=` to `FunctionTransformer` inside `GlobalSklearnTransformer` for known bijections.
fn mlforecast_known_inverse(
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
        return finalize(vec![replace_kwarg_value(
            &fn_call,
            "inverse_func",
            &inverse,
        )?]);
    }
    if let Some(pos_inv) = pos.get(1).copied()
        && pos_inv.kind() == "none"
    {
        return finalize(vec![Replacement {
            range: pos_inv.range(),
            text: inverse,
        }]);
    }
    finalize(vec![insert_kwarg(
        &fn_call,
        source,
        "inverse_func",
        &inverse,
    )?])
}

/// Fix 8: Upserts `functional=` in `model_diagnostics.decompose()` for known `scikit-learn` scoring functions.
fn model_diag_known_functional(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let scoring = keyword_arg(&call, "scoring_function")?;
    let leaf = match scoring.kind().as_ref() {
        "identifier" => scoring.text().into_owned(),
        "attribute" => scoring.field("attribute")?.text().into_owned(),
        _ => return None,
    };
    let functional = match leaf.as_str() {
        "mean_squared_error"
        | "root_mean_squared_error"
        | "log_loss"
        | "brier_score_loss"
        | "mean_poisson_deviance"
        | "mean_gamma_deviance"
        | "mean_tweedie_deviance" => "\"mean\"",
        "mean_absolute_error" => "\"median\"",
        "mean_pinball_loss" => "\"quantile\"",
        _ => return None,
    };
    finalize(vec![upsert_kwarg(&call, source, "functional", functional)?])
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
    let side = string_literal(right_expr)?;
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
        || string_literal(&left_expr.field("subscript")?).as_deref() != Some("_merge")
    {
        return None;
    }
    Some((m_inner.text().into_owned(), expected_how, new_how))
}

/// Fix 9: Rewrites a `pandas` `how="left", indicator=True` merge plus `_merge == "left_only"` filter to `left_anti`.
fn pandas_merge_left_anti(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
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
    let scope = enclosing_scope(&outer_sub).unwrap_or_else(|| outer_sub.root().root());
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
    if string_literal(&how_val).as_deref() != Some(expected_how) {
        return None;
    }
    let merge_args = merge_call.field("arguments")?;
    let items = non_comment_children(&merge_args);
    let ind_idx = items.iter().position(|item| {
        item.kind() == "keyword_argument"
            && item.field("name").is_some_and(|n| n.text() == "indicator")
            && item.field("value").is_some_and(|v| v.kind() == "true")
    })?;
    finalize(vec![
        replace_kwarg_value(&merge_call, "how", new_how)?,
        delete_delimited_span(&merge_args, &items, ind_idx, ind_idx, source)?,
        Replacement {
            range: outer_sub.range(),
            text: m_name,
        },
    ])
}

/// Fix 10: Rewrites `rescale=True` to `rescale=False` in `arch` volatility model constructors.
fn arch_rescaled_units(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    finalize(vec![replace_kwarg_value(&call, "rescale", "False")?])
}

/// Returns whether `attr` names a bootstrap result attribute on an `arch` comparison object.
fn is_arch_result_attr(attr: &str) -> bool {
    matches!(
        attr,
        "pvalues"
            | "critical_values"
            | "better_models"
            | "superior_models"
            | "included"
            | "excluded"
    )
}

/// Fix 11: Inserts `.compute()` before reading results on an `arch` comparison object, hoisting inline calls.
fn arch_insert_compute(
    matched: &Node<'_>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    if matched.kind() != "attribute" {
        return None;
    }
    let obj = matched.field("object")?;
    let stmt = statement_around(matched.clone())?;
    if !matches!(
        stmt.kind().as_ref(),
        "expression_statement" | "return_statement"
    ) || inside_deferred_expr(matched, &stmt)
    {
        return None;
    }
    let indent = indent_of(source, &stmt)?;
    let insert_at = stmt.range().start;
    if obj.kind() == "identifier" {
        let name = obj.text().into_owned();
        let first_read_stmt = stmt
            .prev_all()
            .filter(|earlier| {
                earlier.dfs().any(|node| {
                    node.kind() == "attribute"
                        && node
                            .field("object")
                            .is_some_and(|o| is_identifier_named(&o, &name))
                        && node
                            .field("attribute")
                            .is_some_and(|a| is_arch_result_attr(&a.text()))
                })
            })
            .last();
        let target_stmt = first_read_stmt.as_ref().unwrap_or(&stmt);
        let target_indent = indent_of(source, target_stmt)?;
        let target_pos = target_stmt.range().start;
        return finalize(vec![Replacement {
            range: target_pos..target_pos,
            text: format!("{name}.compute()\n{target_indent}"),
        }]);
    }
    if obj.kind() == "call" {
        let tmp = fresh_name(index, "comparison");
        return finalize(vec![
            Replacement {
                range: insert_at..insert_at,
                text: format!("{tmp} = {}\n{indent}{tmp}.compute()\n{indent}", obj.text()),
            },
            Replacement {
                range: obj.range(),
                text: tmp,
            },
        ]);
    }
    None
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

/// Fix 12: Rewrites `dspy.configure(...)` inside `forward()` to `with dspy.context(...):` and indents siblings.
fn dspy_configure_to_context(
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
    let mut rendered = format!("with {ctx_callee}{}:{tail}", args.text());
    for line in source[after_newline..block_end].split('\n') {
        rendered.push('\n');
        if !line.trim().is_empty() {
            rendered.push_str(step);
            rendered.push_str(line);
        }
    }
    finalize(vec![Replacement {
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

/// Fix 13: Sets `interactions=0` on the `ExplainableBoosting*` constructor bound to `obj.monotonize(...)`.
fn ebm_zero_interactions(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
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
    finalize(vec![upsert_kwarg(&ctor, source, "interactions", "0")?])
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
    let scope = enclosing_scope(other_stmt).unwrap_or_else(|| other_stmt.root().root());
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

/// Fix 14: Collapses paired `m.predict(X)` and `m.predict_interval(X)`/`predict_set(X)` into one call.
fn mapie_collapse_predict_interval(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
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
    finalize(edits)
}

/// Returns whether `name` is exported in any module-level `__all__` string literal.
fn exported_in_dunder_all(module: &Node<'_>, name: &str) -> bool {
    module.named_children().any(|stmt| {
        stmt.kind() == "expression_statement"
            && stmt.named_children().next().is_some_and(|assign| {
                assign.kind() == "assignment"
                    && assign
                        .field("left")
                        .is_some_and(|left| is_identifier_named(&left, "__all__"))
                    && assign.field("right").is_some_and(|rhs| {
                        rhs.dfs()
                            .any(|node| string_literal(&node).as_deref() == Some(name))
                    })
            })
    })
}

/// Returns whether `target_name` collides with an existing identifier in `scope_range` outside `alias_range`.
fn has_name_collision(
    target_name: &str,
    scope_range: &Range<usize>,
    alias_range: &Range<usize>,
    index: &FileIndex<'_>,
) -> bool {
    index.occurrences(target_name).iter().any(|occ| {
        let range = occ.range();
        range.start >= scope_range.start
            && range.end <= scope_range.end
            && !(range.start >= alias_range.start && range.end <= alias_range.end)
            && !is_non_var_identifier(occ)
    })
}

/// Renames an import alias binding and every non-shadowed reference to it within its scope.
fn rename_import_alias(
    import_stmt: &Node<'_>,
    alias_node: &Node<'_>,
    target_name: &str,
    alias_range: Range<usize>,
    alias_replacement: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let parent = import_stmt.parent()?;
    let scope = if parent.kind() == "module" {
        parent
    } else if parent.kind() == "block"
        && let Some(owner) = parent.parent()
        && owner.kind() == "function_definition"
    {
        owner
    } else {
        return None;
    };
    if scope.dfs().any(|node| node.kind() == "wildcard_import") {
        return None;
    }
    scope_allows_rewrite(&scope)?;
    let old_name = alias_node.text().into_owned();
    let scope_range = scope.range();
    if (scope.kind() == "module" && exported_in_dunder_all(&scope, &old_name))
        || has_name_collision(target_name, &scope_range, &alias_range, index)
    {
        return None;
    }
    let mut edits = vec![Replacement {
        range: alias_range,
        text: alias_replacement.to_owned(),
    }];
    for occ in index.occurrences(&old_name) {
        let range = occ.range();
        if range.start < scope_range.start
            || range.end > scope_range.end
            || range == alias_node.range()
            || is_non_var_identifier(occ)
        {
            continue;
        }
        if imported_at(occ, alias_node) {
            edits.push(Replacement {
                range,
                text: target_name.to_owned(),
            });
            continue;
        }
        let in_nested_scope = occ
            .ancestors()
            .take_while(|anc| anc.range() != scope_range)
            .any(|anc| {
                matches!(
                    anc.kind().as_ref(),
                    "function_definition"
                        | "class_definition"
                        | "lambda"
                        | "list_comprehension"
                        | "dictionary_comprehension"
                        | "set_comprehension"
                        | "generator_expression"
                )
            });
        if !in_nested_scope {
            return None;
        }
    }
    finalize(edits)
}

/// Fix 15: Rewrites `import numpy as X` to `import numpy as np` and updates non-shadowed references.
fn normalize_numpy_alias(matched: &Node<'_>, index: &FileIndex<'_>) -> Option<Vec<Replacement>> {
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum StringFlavor {
    Raw,
    Standard,
}

/// Converts an all-caps string body to sentence case while preserving HTML tags and escape sequences.
fn sentence_case_content(content: &str, flavor: StringFlavor) -> String {
    let mut out = String::with_capacity(content.len());
    let mut in_tag = false;
    let mut escaped = false;
    let mut seen_letter = false;
    for ch in content.chars() {
        if escaped {
            out.push(ch);
            escaped = false;
            continue;
        }
        if flavor == StringFlavor::Standard && ch == '\\' {
            out.push(ch);
            escaped = true;
            continue;
        }
        if ch == '<' {
            out.push(ch);
            in_tag = true;
            continue;
        }
        if ch == '>' {
            out.push(ch);
            in_tag = false;
            continue;
        }
        if in_tag {
            out.push(ch);
            continue;
        }
        if ch.is_alphabetic() {
            if seen_letter {
                for lower in ch.to_lowercase() {
                    out.push(lower);
                }
            } else {
                for upper in ch.to_uppercase() {
                    out.push(upper);
                }
                seen_letter = true;
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Fix 16: Converts an all-caps `plotly` title string literal to sentence case, preserving quotes and prefix.
fn plotly_sentence_case_title(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    if matched.kind() != "string" {
        return None;
    }
    let mut start = String::new();
    let mut end = String::new();
    let mut content = String::new();
    for part in matched.children() {
        match part.kind().as_ref() {
            "string_start" => start.push_str(&part.text()),
            "string_content" => content.push_str(&part.text()),
            "string_end" => end.push_str(&part.text()),
            _ => return None,
        }
    }
    if start.is_empty() || end.is_empty() || content.is_empty() {
        return None;
    }
    let raw_string = start.contains(['r', 'R']);
    let flavor = if raw_string {
        StringFlavor::Raw
    } else {
        StringFlavor::Standard
    };
    let converted = sentence_case_content(&content, flavor);
    if converted == content {
        return None;
    }
    finalize(vec![Replacement {
        range: matched.range(),
        text: format!("{start}{converted}{end}"),
    }])
}

/// Fix 17: Adds `seed=0` to unseeded `pymoo.optimize.minimize(...)` calls (removing
/// `np.random.seed(...)`) or rewrites global `np.random.<fn>` calls inside `_do(...)` to use
/// `random_state`.
fn pymoo_seed_minimize(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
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
    let scope = enclosing_scope(&seed_stmt).unwrap_or_else(|| seed_stmt.root().root());
    let mut edits = Vec::new();
    for node in scope.dfs() {
        if node.kind() != "call" || callee_leaf(&node).as_deref() != Some("minimize") {
            continue;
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
    finalize(edits)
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
        let param_items = non_comment_children(&params);
        let insert_at = param_items
            .iter()
            .find(|p| p.kind() == "dictionary_splat_pattern")
            .map(|p| (p.range().start, "random_state=None, "))
            .or_else(|| {
                let close = params.range().end.checked_sub(1)?;
                let prefix = if param_items.is_empty() {
                    "random_state=None"
                } else if source[..close].trim_end().ends_with(',') {
                    " random_state=None"
                } else {
                    ", random_state=None"
                };
                Some((close, prefix))
            })?;
        edits.push(Replacement {
            range: insert_at.0..insert_at.0,
            text: insert_at.1.to_owned(),
        });
    }
    finalize(edits)
}

/// Returns the `perf_counter` callee replacement for a zero-arg `time()` or `monotonic()` call.
fn perf_counter_callee(call: &Node<'_>) -> Option<String> {
    if call.kind() != "call" {
        return None;
    }
    let args = call.field("arguments")?;
    if !non_comment_children(&args).is_empty() {
        return None;
    }
    let func = call.field("function")?;
    match func.kind().as_ref() {
        "attribute"
            if matches!(
                func.field("attribute")?.text().as_ref(),
                "time" | "monotonic"
            ) =>
        {
            Some(format!("{}.perf_counter", func.field("object")?.text()))
        }
        "identifier" if matches!(func.text().as_ref(), "time" | "monotonic") => {
            Some("perf_counter".to_owned())
        }
        _ => None,
    }
}

/// Fix 18: Rewrites matched `time.time()`/`time.monotonic()` elapsed-time pairs to `perf_counter()`.
fn python_perf_counter(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    if matched.kind() != "binary_operator" {
        return None;
    }
    if matched.field("operator")?.text() != "-" {
        return None;
    }
    let end_call = matched.field("left")?;
    let start_ident = matched.field("right")?;
    if start_ident.kind() != "identifier" {
        return None;
    }
    let end_replacement = perf_counter_callee(&end_call)?;
    let stmt = statement_around(matched.clone())?;
    let (_, assign) = find_binding_in_scope(&stmt, &start_ident.text())?;
    let start_call = assign.field("right")?;
    let start_replacement = perf_counter_callee(&start_call)?;
    if start_replacement != end_replacement {
        return None;
    }
    finalize(vec![
        Replacement {
            range: start_call.field("function")?.range(),
            text: start_replacement,
        },
        Replacement {
            range: end_call.field("function")?.range(),
            text: end_replacement,
        },
    ])
}

/// Fix 19: Removes an import alias `from m import X as Y` (or redundant `X as X`) and renames references.
fn unalias_import(matched: &Node<'_>, index: &FileIndex<'_>) -> Option<Vec<Replacement>> {
    if matches!(
        matched.kind().as_ref(),
        "import_from_statement" | "import_statement"
    ) {
        let mut edits = Vec::new();
        for child in matched.named_children() {
            if child.kind() == "aliased_import"
                && let (Some(name), Some(alias)) = (child.field("name"), child.field("alias"))
                && name.text() == alias.text()
            {
                edits.push(Replacement {
                    range: child.range(),
                    text: name.text().into_owned(),
                });
            }
        }
        return finalize(edits);
    }
    if matched.kind() != "aliased_import" {
        return None;
    }
    let import_stmt = matched.parent()?;
    if !matches!(
        import_stmt.kind().as_ref(),
        "import_from_statement" | "import_statement"
    ) {
        return None;
    }
    let name_node = matched.field("name")?;
    let alias_node = matched.field("alias")?;
    let target_name = name_node.text().into_owned();
    if target_name.contains('.') {
        return None;
    }
    let root = matched.root().root();
    let other_same_name_import = root.dfs().any(|node| {
        node.kind() == "aliased_import"
            && node.range() != matched.range()
            && node.field("name").is_some_and(|n| n.text() == target_name)
    });
    if other_same_name_import {
        return None;
    }
    if target_name == alias_node.text() {
        return finalize(vec![Replacement {
            range: matched.range(),
            text: target_name,
        }]);
    }
    rename_import_alias(
        &import_stmt,
        &alias_node,
        &target_name,
        matched.range(),
        &target_name,
        index,
    )
}

/// Returns whether a class body consists solely of optional docstring and simple annotated fields.
fn is_simple_record_body(body: &Node<'_>) -> bool {
    let mut field_count = 0usize;
    let mut first_stmt = true;
    for stmt in body.named_children() {
        if stmt.kind() == "comment" {
            continue;
        }
        if first_stmt
            && stmt.kind() == "expression_statement"
            && stmt
                .named_children()
                .next()
                .is_some_and(|n| matches!(n.kind().as_ref(), "string" | "concatenated_string"))
        {
            first_stmt = false;
            continue;
        }
        first_stmt = false;
        if stmt.kind() != "expression_statement" {
            return false;
        }
        let Some(assign) = stmt.named_children().next() else {
            return false;
        };
        if assign.kind() != "assignment" {
            return false;
        }
        let Some(left) = assign.field("left") else {
            return false;
        };
        let Some(ty) = assign.field("type") else {
            return false;
        };
        if left.kind() != "identifier" || left.text().starts_with("__") {
            return false;
        }
        if ty.dfs().any(|n| {
            n.kind() == "identifier" && matches!(n.text().as_ref(), "ClassVar" | "InitVar")
        }) {
            return false;
        }
        if let Some(rhs) = assign.field("right")
            && rhs.dfs().any(|n| {
                n.kind() == "call"
                    && callee_leaf(&n).is_some_and(|leaf| matches!(leaf.as_str(), "field" | "ib"))
            })
        {
            return false;
        }
        field_count += 1;
    }
    field_count > 0
}

/// Fix 20: Rewrites a simple frozen `@dataclass(...)` record class to `class Name(NamedTuple):`.
fn dataclass_to_namedtuple(
    matched: &Node<'_>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    if matched.kind() != "class_definition" || matched.field("superclasses").is_some() {
        return None;
    }
    let decorated = matched.parent()?;
    if decorated.kind() != "decorated_definition" {
        return None;
    }
    let decorators: Vec<Node<'_>> = decorated
        .named_children()
        .filter(|child| child.kind() == "decorator")
        .collect();
    let [decorator] = decorators.as_slice() else {
        return None;
    };
    if !decorator.text().contains("frozen") {
        return None;
    }
    let body = matched.field("body")?;
    if !is_simple_record_body(&body) {
        return None;
    }
    let shadowed = index
        .occurrences("NamedTuple")
        .iter()
        .any(|occ| (is_bound(occ) || is_parameter_name(occ)) && import_binding(occ).is_none());
    if shadowed {
        return None;
    }
    let class_name = matched.field("name")?;
    let name_end = class_name.range().end;
    finalize(vec![
        delete_full_line(decorator, source)?,
        Replacement {
            range: name_end..name_end,
            text: "(NamedTuple)".to_owned(),
        },
    ])
}

/// Maps a `dict.setdefault(k, default)` literal second argument to its `defaultdict` factory name.
fn defaultdict_factory(default_arg: &Node<'_>) -> Option<&'static str> {
    match default_arg.text().as_ref() {
        "[]" | "list()" => Some("list"),
        "{}" | "dict()" => Some("dict"),
        "set()" => Some("set"),
        "0" => Some("int"),
        _ => None,
    }
}

/// Returns the `dict` identifier at the root of an assignment type annotation, if any.
fn root_dict_type_ident<'t>(ty: &Node<'t>) -> Option<Node<'t>> {
    let inner = ty.named_children().next()?;
    match inner.kind().as_ref() {
        "identifier" if inner.text() == "dict" => Some(inner),
        "generic_type" => inner
            .named_children()
            .next()
            .filter(|n| is_identifier_named(n, "dict")),
        _ => None,
    }
}

/// Collects indexing rewrites for every `dict_name.setdefault(k, default)` in `scope` after `init_end`.
fn collect_setdefault_edits(
    scope: &Node<'_>,
    init_end: usize,
    dict_name: &str,
    factory: &str,
    edits: &mut Vec<Replacement>,
) -> Option<()> {
    for node in scope.dfs() {
        if node.kind() != "call" || node.range().start < init_end {
            continue;
        }
        let Some(f) = node.field("function") else {
            continue;
        };
        if f.kind() != "attribute"
            || f.field("attribute")
                .is_none_or(|a| a.text() != "setdefault")
            || f.field("object")
                .is_none_or(|o| !is_identifier_named(&o, dict_name))
        {
            continue;
        }
        let args = node.field("arguments")?;
        let call_items = non_comment_children(&args);
        let [key, default] = call_items.as_slice() else {
            return None;
        };
        if defaultdict_factory(default) != Some(factory) {
            return None;
        }
        edits.push(Replacement {
            range: node.range(),
            text: format!("{dict_name}[{}]", key.text()),
        });
    }
    Some(())
}

/// Fix 21: Rewrites `d = {}` plus `d.setdefault(k, [])` to `d = defaultdict(list)` plus `d[k]`.
fn setdefault_to_defaultdict(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let func = call.field("function")?;
    if func.kind() != "attribute" || func.field("attribute")?.text() != "setdefault" {
        return None;
    }
    let dict_obj = func.field("object")?;
    if dict_obj.kind() != "identifier" {
        return None;
    }
    let dict_name = dict_obj.text().into_owned();
    let args = call.field("arguments")?;
    let items = non_comment_children(&args);
    let [key_arg, default_arg] = items.as_slice() else {
        return None;
    };
    if matches!(
        key_arg.kind().as_ref(),
        "keyword_argument" | "list_splat" | "dictionary_splat"
    ) || matches!(
        default_arg.kind().as_ref(),
        "keyword_argument" | "list_splat" | "dictionary_splat"
    ) {
        return None;
    }
    let factory = defaultdict_factory(default_arg)?;
    let stmt = statement_around(call.clone())?;
    let (init_stmt, init_assign) = find_binding_in_scope(&stmt, &dict_name)?;
    let init_rhs = init_assign.field("right")?;
    let empty_dict = (init_rhs.kind() == "dictionary"
        && non_comment_children(&init_rhs).is_empty())
        || init_rhs.text() == "dict()";
    if !empty_dict {
        return None;
    }
    let scope = enclosing_scope(&init_stmt).unwrap_or_else(|| init_stmt.root().root());
    let init_left = init_assign.field("left")?;
    let reassigned = scope.dfs().any(|node| {
        is_identifier_named(&node, &dict_name)
            && node.range() != init_left.range()
            && (is_bound(&node) || is_parameter_name(&node))
    });
    if reassigned {
        return None;
    }
    let mut edits = vec![Replacement {
        range: init_rhs.range(),
        text: format!("defaultdict({factory})"),
    }];
    if let Some(ty) = init_assign.field("type")
        && let Some(dict_ty) = root_dict_type_ident(&ty)
    {
        edits.push(Replacement {
            range: dict_ty.range(),
            text: "defaultdict".to_owned(),
        });
    }
    collect_setdefault_edits(
        &scope,
        init_stmt.range().end,
        &dict_name,
        factory,
        &mut edits,
    )?;
    finalize(edits)
}

/// Divides a non-negative decimal literal in `[0, 100]` by `100` using exact decimal digit shifting.
fn divide_decimal_by_100(raw: &str) -> Option<(f64, String)> {
    if raw.contains(['e', 'E', '-', '+']) {
        return None;
    }
    let clean: String = raw.chars().filter(|&ch| ch != '_').collect();
    let value: f64 = clean.parse().ok()?;
    if !(0.0..=100.0).contains(&value) {
        return None;
    }
    let (int_part, frac_part) = clean.split_once('.').unwrap_or((&clean, ""));
    if int_part.is_empty() && frac_part.is_empty() {
        return None;
    }
    if !int_part.bytes().all(|b| b.is_ascii_digit())
        || !frac_part.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let int_trimmed = int_part.trim_start_matches('0');
    let digits = format!("{int_trimmed}{frac_part}");
    let shifted = if int_trimmed.len() > 2 {
        let split = int_trimmed.len() - 2;
        format!("{}.{}", &digits[..split], &digits[split..])
    } else {
        let zeros = "0".repeat(2 - int_trimmed.len());
        format!("0.{zeros}{digits}")
    };
    let (whole, frac) = shifted.split_once('.')?;
    let frac_trimmed = frac.trim_end_matches('0');
    let formatted = if frac_trimmed.is_empty() {
        format!("{whole}.0")
    } else {
        format!("{whole}.{frac_trimmed}")
    };
    Some((value, formatted))
}

/// Fix 22: Converts percentage numeric quantiles in `(1, 100]` to `[0, 1]` fractions.
fn quantile_percent_to_fraction(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let val =
        keyword_arg(&call, "default_quantiles").or_else(|| keyword_arg(&call, "quantiles"))?;
    match val.kind().as_ref() {
        "integer" | "float" => {
            let (num, converted) = divide_decimal_by_100(&val.text())?;
            if num <= 1.0 {
                return None;
            }
            finalize(vec![Replacement {
                range: val.range(),
                text: converted,
            }])
        }
        "list" | "tuple" => {
            let elems = non_comment_children(&val);
            if elems.is_empty() {
                return None;
            }
            let mut parsed = Vec::with_capacity(elems.len());
            let mut any_gt_one = false;
            let mut any_fractional_unit = false;
            for elem in elems {
                if !matches!(elem.kind().as_ref(), "integer" | "float") {
                    return None;
                }
                let (num, converted) = divide_decimal_by_100(&elem.text())?;
                if num > 1.0 {
                    any_gt_one = true;
                } else if num > 0.0 && elem.kind() == "float" {
                    any_fractional_unit = true;
                }
                parsed.push((elem.range(), converted));
            }
            if !any_gt_one || any_fractional_unit {
                return None;
            }
            let edits = parsed
                .into_iter()
                .map(|(range, text)| Replacement { range, text })
                .collect();
            finalize(edits)
        }
        _ => None,
    }
}

/// Fix 23: Drops an unknown option entry from `scipy.optimize.minimize(..., options=...)`.
fn scipy_drop_unknown_option(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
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
    finalize(vec![delete_delimited_span(
        &container, &items, idx, idx, source,
    )?])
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

/// Fix 24: Sets `positive=True` on the downstream linear estimator in a `MonotonicSplineTransformer` pipeline.
fn sklego_spline_positive(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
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
    finalize(edits)
}

/// Fix 25: Increments an odd integer literal `n_components` by 1 in `skrub.MinHashEncoder`.
fn skrub_even_minhash_components(matched: &Node<'_>) -> Option<Vec<Replacement>> {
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
    finalize(vec![replace_kwarg_value(
        &call,
        "n_components",
        &even.to_string(),
    )?])
}

/// Finds the nearest earlier `obj_name.forecast(...)` call before `statement` in the same scope.
fn find_preceding_forecast<'t>(statement: &Node<'t>, obj_name: &str) -> Option<Node<'t>> {
    let mut current = statement.clone();
    loop {
        for earlier in current.prev_all() {
            if earlier.kind() != "expression_statement" {
                continue;
            }
            let Some(inner) = earlier.named_children().next() else {
                continue;
            };
            let candidate = if inner.kind() == "assignment" {
                inner.field("right")
            } else {
                Some(inner)
            };
            if let Some(call) = candidate
                && call.kind() == "call"
                && let Some(func) = call.field("function")
                && func.kind() == "attribute"
                && func
                    .field("attribute")
                    .is_some_and(|a| a.text() == "forecast")
                && func
                    .field("object")
                    .is_some_and(|o| is_identifier_named(&o, obj_name))
            {
                return Some(call);
            }
        }
        let parent_block = current.parent()?;
        let owner = parent_block.parent()?;
        if matches!(
            owner.kind().as_ref(),
            "function_definition" | "class_definition" | "module"
        ) {
            return None;
        }
        current = statement_around(owner)?;
    }
}

/// Fix 26: Sets `fitted=True` on the preceding `StatsForecast.forecast(...)` call.
fn statsforecast_add_fitted(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let func = call.field("function")?;
    if func.kind() != "attribute" || func.field("attribute")?.text() != "forecast_fitted_values" {
        return None;
    }
    let obj = func.field("object")?;
    if obj.kind() != "identifier" {
        return None;
    }
    let stmt = statement_around(call.clone())?;
    let forecast_call = find_preceding_forecast(&stmt, &obj.text())?;
    let args = forecast_call.field("arguments")?;
    let items = non_comment_children(&args);
    if items
        .iter()
        .any(|item| matches!(item.kind().as_ref(), "list_splat" | "dictionary_splat"))
        || positional_args(&items).len() >= 3
    {
        return None;
    }
    finalize(vec![upsert_kwarg(
        &forecast_call,
        source,
        "fitted",
        "True",
    )?])
}

/// Returns whether `leaf` names an `XGBoost` quantile matrix constructor.
fn is_quantile_dmatrix(leaf: &str) -> bool {
    matches!(leaf, "QuantileDMatrix" | "ExtMemQuantileDMatrix")
}

/// Fix 27: Inserts or updates `ref=<dtrain>` on an evaluation `QuantileDMatrix` call.
fn xgboost_quantile_ref(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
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
        return finalize(vec![upsert_kwarg(&qdm_call, source, "ref", &dtrain_name)?]);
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
    finalize(vec![upsert_kwarg(&eval_call, source, "ref", &train_name)?])
}

/// Fix 28: Moves an `EarlyStopping(...)` binding from before a `for` loop to the top of its body.
fn xgboost_fresh_early_stopping(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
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
    let scope = enclosing_scope(&for_stmt).unwrap_or_else(|| for_stmt.root().root());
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
    finalize(vec![
        delete_statement_or_pass(&cb_stmt, source)?,
        Replacement {
            range: insert_at..insert_at,
            text: format!("{moved_stmt}\n{body_indent}"),
        },
    ])
}
