//! Additional structured typed-hole plan extractors and executors for [`super::plan::FixPlanSpec`].

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

use super::plan::{
    EvidenceKind, HoleSpec, PlanAnswer, extract_expr_candidates, top_level_statement,
};
use super::plan_apply::{
    find_import_offset, required_str, validate_identifier, validate_python_expr,
};
use crate::rewrite::call_edit::{
    insert_kwarg_allowing_splat, insert_positional_arg, replace_kwarg_value, target_call,
};
use crate::syntax::{self, Node, Root};
use crate::text_edit::Replacement;

pub(crate) use crate::fix_spec::{
    ArgSlotSpec, BindingTargetMode, ChainMethodMode, RewriteTargetMode,
};

/// Extracts holes and candidates for multi-slot call argument replacement.
pub(crate) fn replace_call_args_details(
    node: &Node<'_>,
    slots: &[ArgSlotSpec],
    extra_kwargs: &BTreeMap<String, String>,
    evidence: EvidenceKind,
) -> (Vec<HoleSpec>, Value, Vec<Value>) {
    let ranked = extract_expr_candidates(node, evidence);
    let mut holes = Vec::with_capacity(slots.len());
    let mut cand_map = serde_json::Map::new();
    for (idx, slot) in slots.iter().enumerate() {
        let fallback = slot
            .default
            .clone()
            .or_else(|| ranked.get(idx).cloned())
            .or_else(|| ranked.first().cloned())
            .unwrap_or_else(|| slot.name.clone());
        cand_map.insert(slot.name.clone(), json!(fallback));
        holes.push(HoleSpec {
            name: slot.name.clone(),
            kind: "python-expr".to_owned(),
            choices: Vec::new(),
            default: Some(json!(fallback)),
        });
    }
    let ev = json!({
        "slots": slots,
        "extra_kwargs": extra_kwargs,
        "call": target_call(node).map(|c| c.text().into_owned()),
        "ranked_variables": ranked,
    });
    (holes, ev, vec![Value::Object(cand_map)])
}

/// Executes [`super::plan::FixPlanSpec::ReplaceCallArgs`].
pub(crate) fn apply_replace_call_args(
    source: &str,
    node: &Node<'_>,
    slots: &[ArgSlotSpec],
    extra_kwargs: &BTreeMap<String, String>,
    delete_kwargs: &[String],
    answer: &PlanAnswer,
) -> Result<Vec<Replacement>> {
    let call = target_call(node).context("matched node is not inside a call")?;
    let args = call.field("arguments").context("call has no arguments")?;
    let items: Vec<Node<'_>> = args
        .named_children()
        .filter(|n| n.kind() != "comment")
        .collect();
    let positional: Vec<&Node<'_>> = items
        .iter()
        .take_while(|n| {
            !matches!(
                n.kind().as_ref(),
                "keyword_argument" | "list_splat" | "dictionary_splat"
            )
        })
        .collect();
    let mut edits = Vec::new();
    let mut inserts: Vec<(String, String)> = Vec::new();

    for slot in slots {
        let Some(raw) = answer.params.get(&slot.name).and_then(Value::as_str) else {
            continue;
        };
        let expr = raw.trim();
        validate_python_expr(expr)?;
        if slot.nested_predict {
            if let Some(arg) = find_nested_predict_arg(&call) {
                edits.push(Replacement {
                    range: arg.range(),
                    text: expr.to_owned(),
                });
            }
            continue;
        }
        if let Some(kw) = &slot.kwarg
            && let Some(rep) = replace_kwarg_value(&call, kw, expr)
        {
            edits.push(rep);
        } else if let Some(idx) = slot.positional_index
            && let Some(arg) = positional.get(idx)
        {
            edits.push(Replacement {
                range: arg.range(),
                text: expr.to_owned(),
            });
        } else if let Some(kw) = &slot.kwarg {
            inserts.push((kw.clone(), expr.to_owned()));
        } else if let Some(idx) = slot.positional_index
            && let Some(rep) = insert_positional_arg(&call, source, idx, expr)
        {
            edits.push(rep);
        }
    }

    for (kw, val) in extra_kwargs {
        if let Some(rep) = replace_kwarg_value(&call, kw, val) {
            edits.push(rep);
        } else if !has_kwarg(&items, kw) {
            inserts.push((kw.clone(), val.clone()));
        }
    }

    let mut deleted_count = 0usize;
    for kw in delete_kwargs {
        if let Some(rep) = delete_named_kwarg(&args, &items, kw, source) {
            deleted_count += 1;
            edits.push(rep);
        }
    }

    if !inserts.is_empty() {
        let joined = inserts
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(", ");
        if deleted_count >= items.len() && !items.is_empty() {
            if let (Some(open), Some(close)) = (
                args.range().start.checked_add(1),
                args.range().end.checked_sub(1),
            ) {
                edits.clear();
                edits.push(Replacement {
                    range: open..close,
                    text: joined,
                });
            }
        } else if let Some(close) = args.range().end.checked_sub(1) {
            let prefix = trailing_arg_prefix(source, &items, close);
            edits.push(Replacement {
                range: close..close,
                text: format!("{prefix}{joined}"),
            });
        }
    }
    ensure!(!edits.is_empty(), "replace-call-args produced no edits");
    Ok(edits)
}

fn trailing_arg_prefix(source: &str, items: &[Node<'_>], close: usize) -> &'static str {
    let Some(last) = items.last() else {
        return "";
    };
    let has_trailing_comma = source[last.range().end..close]
        .lines()
        .map(|line| line.split('#').next().unwrap_or(""))
        .any(|code| code.contains(','));
    if has_trailing_comma { " " } else { ", " }
}

fn find_nested_predict_arg<'t>(call: &Node<'t>) -> Option<Node<'t>> {
    for n in call.dfs() {
        if n.range() == call.range() || n.kind() != "call" {
            continue;
        }
        let func = n.field("function")?;
        if func.kind() == "attribute"
            && func.field("attribute").is_some_and(|a| {
                matches!(
                    a.text().as_ref(),
                    "predict" | "predict_proba" | "decision_function"
                )
            })
            && let Some(inner_args) = n.field("arguments")
            && let Some(first) = inner_args.named_children().find(|c| c.kind() != "comment")
        {
            return Some(first);
        }
    }
    None
}

fn has_kwarg(items: &[Node<'_>], name: &str) -> bool {
    items.iter().any(|n| {
        n.kind() == "keyword_argument" && n.field("name").is_some_and(|k| k.text() == name)
    })
}

fn delete_named_kwarg(
    args: &Node<'_>,
    items: &[Node<'_>],
    name: &str,
    source: &str,
) -> Option<Replacement> {
    let idx = items.iter().position(|n| {
        n.kind() == "keyword_argument" && n.field("name").is_some_and(|k| k.text() == name)
    })?;
    let range = items[idx].range();
    let args_range = args.range();
    let close = args_range.end.checked_sub(1)?;
    if items.len() == 1 {
        let open = args_range.start.checked_add(1)?;
        return Some(Replacement {
            range: open..close,
            text: String::new(),
        });
    }
    if idx + 1 < items.len() {
        return Some(Replacement {
            range: range.start..items[idx + 1].range().start,
            text: String::new(),
        });
    }
    let prev_end = items[idx - 1].range().end;
    let comma = source[prev_end..range.start].find(',')?;
    Some(Replacement {
        range: (prev_end + comma)..range.end,
        text: String::new(),
    })
}

/// Details for inserting a statement immediately before the enclosing statement.
pub(crate) fn insert_stmt_before_details(
    node: &Node<'_>,
    template: &str,
    default_expr: Option<&str>,
    evidence: EvidenceKind,
) -> (Vec<HoleSpec>, Value, Vec<Value>) {
    let ranked = extract_expr_candidates(node, evidence);
    let default = default_expr
        .map(ToOwned::to_owned)
        .or_else(|| ranked.first().cloned())
        .unwrap_or_else(|| "y_train".to_owned());
    let holes = vec![expr_hole("expr", &default)];
    let candidates = vec![json!({ "expr": default })];
    let ev = json!({ "template": template, "ranked_variables": ranked });
    (holes, ev, candidates)
}

/// Executes [`super::plan::FixPlanSpec::InsertStatementBefore`].
pub(crate) fn apply_insert_stmt_before(
    source: &str,
    node: &Node<'_>,
    template: &str,
    answer: &PlanAnswer,
) -> Result<Vec<Replacement>> {
    let expr = required_str(answer, "expr")?.trim();
    validate_python_expr(expr)?;
    let rendered = if template.contains("{receiver}") {
        let call = target_call(node).context("matched node is not inside a call")?;
        let receiver = call
            .field("function")
            .filter(|f| f.kind() == "attribute")
            .and_then(|f| f.field("object"))
            .map(|o| o.text().into_owned())
            .context("call has no receiver object")?;
        template
            .replace("{receiver}", &receiver)
            .replace("{expr}", expr)
    } else {
        template.replace("{expr}", expr)
    };
    let stmt = enclosing_statement_node(node).context("cannot locate enclosing statement")?;
    let indent = line_indent(source, stmt.range().start);
    Ok(vec![Replacement {
        range: stmt.range().start..stmt.range().start,
        text: format!("{rendered}\n{indent}"),
    }])
}

/// Details for inserting/replacing a kwarg in a receiver ctor or enclosing class `__init__`.
pub(crate) fn inject_binding_arg_details(
    node: &Node<'_>,
    target_kwarg: &str,
    target_mode: BindingTargetMode,
    default_expr: Option<&str>,
    evidence: EvidenceKind,
) -> (Vec<HoleSpec>, Value, Vec<Value>) {
    let ranked = extract_expr_candidates(node, evidence);
    let default = default_expr
        .map(ToOwned::to_owned)
        .or_else(|| ranked.first().cloned())
        .unwrap_or_else(|| "1".to_owned());
    let holes = vec![expr_hole("expr", &default)];
    let candidates = vec![json!({ "expr": default })];
    let ev = json!({
        "target_kwarg": target_kwarg,
        "target_mode": target_mode,
        "ranked_variables": ranked,
    });
    (holes, ev, candidates)
}

/// Executes [`super::plan::FixPlanSpec::InjectBindingArg`].
pub(crate) fn apply_inject_binding_arg(
    source: &str,
    node: &Node<'_>,
    target_kwarg: &str,
    target_mode: BindingTargetMode,
    answer: &PlanAnswer,
) -> Result<Vec<Replacement>> {
    let expr = required_str(answer, "expr")?.trim();
    validate_python_expr(expr)?;
    let target = match target_mode {
        BindingTargetMode::ReceiverCtor => {
            let call = target_call(node).context("matched node is not inside a call")?;
            let receiver = call
                .field("function")
                .filter(|f| f.kind() == "attribute")
                .and_then(|f| f.field("object"))
                .map(|o| o.text().into_owned())
                .context("matched call has no receiver")?;
            find_binding_ctor_call(node, &receiver)
                .with_context(|| format!("cannot find constructor binding for `{receiver}`"))?
        }
        BindingTargetMode::EnclosingInit => {
            find_enclosing_super_init(node).context("cannot find super().__init__(...) in class")?
        }
    };
    let edit = replace_kwarg_value(&target, target_kwarg, expr)
        .or_else(|| insert_kwarg_allowing_splat(&target, source, target_kwarg, expr))
        .with_context(|| format!("cannot set `{target_kwarg}={expr}` on target call"))?;
    Ok(vec![edit])
}

fn find_binding_ctor_call<'t>(node: &Node<'t>, name: &str) -> Option<Node<'t>> {
    let scope =
        crate::rewrite::scope::enclosing_def_or_class(node).unwrap_or_else(|| node.root().root());
    let limit = node.range().start;
    scope
        .dfs()
        .filter(|n| n.kind() == "assignment" && n.range().end <= limit)
        .filter_map(|assign| {
            let left = assign.field("left")?;
            if left.text() != name {
                return None;
            }
            let right = assign.field("right")?;
            (right.kind() == "call").then_some(right)
        })
        .last()
}

fn find_enclosing_super_init<'t>(node: &Node<'t>) -> Option<Node<'t>> {
    let cls = node.ancestors().find(|a| a.kind() == "class_definition")?;
    cls.dfs().find(|n| {
        n.kind() == "call"
            && n.field("function").is_some_and(|f| {
                f.kind() == "attribute"
                    && f.field("attribute").is_some_and(|a| a.text() == "__init__")
            })
    })
}

/// Details for chaining a method onto a receiver expression.
fn expr_hole(name: &str, default: &str) -> HoleSpec {
    HoleSpec {
        name: name.to_owned(),
        kind: "python-expr".to_owned(),
        choices: Vec::new(),
        default: Some(json!(default)),
    }
}

/// Extracts holes and candidates for receiver-method chaining plans.
pub(crate) fn chain_method_details(
    node: &Node<'_>,
    mode: ChainMethodMode,
    method: Option<&str>,
    evidence: EvidenceKind,
) -> (Vec<HoleSpec>, Value, Vec<Value>) {
    let ranked = extract_expr_candidates(node, evidence);
    let (holes, cand) = match mode {
        ChainMethodMode::InsertBeforeHead => (
            vec![expr_hole("expr", "\"id\"")],
            json!({ "expr": "\"id\"" }),
        ),
        ChainMethodMode::PrependBeforeCall => (
            vec![expr_hole("expr", "\"1D\"")],
            json!({ "expr": "\"1D\"" }),
        ),
        ChainMethodMode::StackToMelt => (
            vec![
                expr_hole("var_name", "\"metric\""),
                expr_hole("value_name", "\"value\""),
            ],
            json!({ "var_name": "\"metric\"", "value_name": "\"value\"" }),
        ),
        ChainMethodMode::PolarsUpsample => (
            vec![
                expr_hole("time_column", "\"date\""),
                expr_hole("every", "\"1d\""),
            ],
            json!({ "time_column": "\"date\"", "every": "\"1d\"" }),
        ),
        ChainMethodMode::PolarsRollingBy => (
            vec![
                expr_hole("by", "\"date\""),
                expr_hole("window_size", "\"7d\""),
            ],
            json!({ "by": "\"date\"", "window_size": "\"7d\"" }),
        ),
        ChainMethodMode::GroupbyRolling => (
            vec![expr_hole("group_col", "\"zone\"")],
            json!({ "group_col": "\"zone\"" }),
        ),
        ChainMethodMode::GroupedTimeLag => (
            vec![
                expr_hole("id_col", "\"unique_id\""),
                expr_hole("time_col", "\"ds\""),
            ],
            json!({ "id_col": "\"unique_id\"", "time_col": "\"ds\"" }),
        ),
        ChainMethodMode::CalendarFreqLag => {
            (vec![expr_hole("freq", "\"D\"")], json!({ "freq": "\"D\"" }))
        }
    };
    let ev = json!({ "mode": mode, "method": method, "ranked_variables": ranked });
    (holes, ev, vec![cand])
}

/// Executes [`super::plan::FixPlanSpec::ChainReceiverMethod`].
pub(crate) fn apply_chain_method(
    tree: &Root,
    source: &str,
    node: &Node<'_>,
    mode: ChainMethodMode,
    method: Option<&str>,
    answer: &PlanAnswer,
) -> Result<Vec<Replacement>> {
    let call = target_call(node).context("matched node is not inside a call")?;
    match mode {
        ChainMethodMode::InsertBeforeHead => apply_insert_before_head(&call, method, answer),
        ChainMethodMode::PrependBeforeCall => apply_prepend_before_call(&call, method, answer),
        ChainMethodMode::StackToMelt => apply_stack_to_melt(&call, answer),
        ChainMethodMode::PolarsUpsample => apply_polars_upsample(&call, answer),
        ChainMethodMode::PolarsRollingBy => apply_polars_rolling_by(&call, answer),
        ChainMethodMode::GroupbyRolling => apply_groupby_rolling(&call, answer),
        ChainMethodMode::GroupedTimeLag => apply_grouped_time_lag(tree, &call, answer),
        ChainMethodMode::CalendarFreqLag => apply_calendar_freq_lag(source, &call, answer),
    }
}

fn apply_insert_before_head(
    call: &Node<'_>,
    method: Option<&str>,
    answer: &PlanAnswer,
) -> Result<Vec<Replacement>> {
    let expr = required_str(answer, "expr")?.trim();
    validate_python_expr(expr)?;
    let head_call = call
        .dfs()
        .find(|n| {
            n.kind() == "call"
                && n.field("function").is_some_and(|f| {
                    f.kind() == "attribute"
                        && f.field("attribute").is_some_and(|a| a.text() == "head")
                })
        })
        .context("cannot find .head(...) in chain")?;
    let recv = head_call
        .field("function")
        .and_then(|f| f.field("object"))
        .context("missing receiver before .head")?;
    let insert_at = recv.range().end;
    let name = method.unwrap_or("sort");
    Ok(vec![Replacement {
        range: insert_at..insert_at,
        text: format!(".{name}({expr})"),
    }])
}

fn apply_prepend_before_call(
    call: &Node<'_>,
    method: Option<&str>,
    answer: &PlanAnswer,
) -> Result<Vec<Replacement>> {
    let expr = required_str(answer, "expr")?.trim();
    validate_python_expr(expr)?;
    let recv = call
        .field("function")
        .filter(|f| f.kind() == "attribute")
        .and_then(|f| f.field("object"))
        .context("missing receiver object")?;
    let insert_at = recv.range().end;
    let name = method.unwrap_or("asfreq");
    Ok(vec![Replacement {
        range: insert_at..insert_at,
        text: format!(".{name}({expr})"),
    }])
}

fn apply_stack_to_melt(call: &Node<'_>, answer: &PlanAnswer) -> Result<Vec<Replacement>> {
    let var_name = required_str(answer, "var_name")?.trim();
    let value_name = required_str(answer, "value_name")?.trim();
    validate_python_expr(var_name)?;
    validate_python_expr(value_name)?;
    let set_idx = call
        .dfs()
        .find(|n| {
            n.kind() == "call"
                && n.field("function").is_some_and(|f| {
                    f.kind() == "attribute"
                        && f.field("attribute")
                            .is_some_and(|a| a.text() == "set_index")
                })
        })
        .context("cannot find .set_index(...) in chain")?;
    let base = set_idx
        .field("function")
        .and_then(|f| f.field("object"))
        .context("missing base frame before .set_index")?;
    let id_vars = set_idx
        .field("arguments")
        .and_then(|a| a.named_children().find(|c| c.kind() != "comment"))
        .context("missing id_vars in .set_index")?;
    Ok(vec![Replacement {
        range: call.range(),
        text: format!(
            "{}.melt(id_vars={}, var_name={var_name}, value_name={value_name})",
            base.text(),
            id_vars.text()
        ),
    }])
}

fn apply_polars_upsample(call: &Node<'_>, answer: &PlanAnswer) -> Result<Vec<Replacement>> {
    let time_col = required_str(answer, "time_column")?.trim();
    let every = required_str(answer, "every")?.trim();
    validate_python_expr(time_col)?;
    validate_python_expr(every)?;
    let recv = call
        .field("function")
        .filter(|f| f.kind() == "attribute")
        .and_then(|f| f.field("object"))
        .context("missing receiver object")?;
    let insert_at = recv.range().end;
    Ok(vec![Replacement {
        range: insert_at..insert_at,
        text: format!(".upsample(time_column={time_col}, every={every})"),
    }])
}

fn apply_polars_rolling_by(call: &Node<'_>, answer: &PlanAnswer) -> Result<Vec<Replacement>> {
    let by = required_str(answer, "by")?.trim();
    let window_size = required_str(answer, "window_size")?.trim();
    validate_python_expr(by)?;
    validate_python_expr(window_size)?;
    let func = call
        .field("function")
        .filter(|f| f.kind() == "attribute")
        .context("missing method attribute")?;
    let recv = func.field("object").context("missing receiver")?;
    let attr = func.field("attribute").context("missing method name")?;
    let new_method = format!("{}_by", attr.text());
    Ok(vec![Replacement {
        range: call.range(),
        text: format!(
            "{}.{new_method}(by={by}, window_size={window_size})",
            recv.text()
        ),
    }])
}

fn apply_groupby_rolling(call: &Node<'_>, answer: &PlanAnswer) -> Result<Vec<Replacement>> {
    let group_col = required_str(answer, "group_col")?.trim();
    validate_python_expr(group_col)?;
    let recv = call
        .field("function")
        .filter(|f| f.kind() == "attribute")
        .and_then(|f| f.field("object"))
        .context("missing receiver before .rolling")?;
    let rolling_args = call
        .field("arguments")
        .context("missing .rolling arguments")?
        .text();
    let (target_range, agg_suffix) = call
        .parent()
        .filter(|p| p.kind() == "attribute")
        .and_then(|attr_node| {
            let outer = attr_node.parent().filter(|p| p.kind() == "call")?;
            let method = attr_node.field("attribute")?.text();
            let args = outer.field("arguments")?.text();
            Some((outer.range(), format!(".{method}{args}")))
        })
        .unwrap_or_else(|| (call.range(), String::new()));
    let rewritten = if recv.kind() == "subscript" {
        let base = recv
            .field("value")
            .context("missing frame before subscript")?;
        let col = recv
            .field("subscript")
            .context("missing column subscript")?;
        format!(
            "{}.groupby({group_col})[{}].transform(lambda values: values.rolling{rolling_args}{agg_suffix})",
            base.text(),
            col.text()
        )
    } else {
        format!(
            "{}.groupby({group_col}).transform(lambda values: values.rolling{rolling_args}{agg_suffix})",
            recv.text()
        )
    };
    Ok(vec![Replacement {
        range: target_range,
        text: rewritten,
    }])
}

fn apply_grouped_time_lag(
    tree: &Root,
    call: &Node<'_>,
    answer: &PlanAnswer,
) -> Result<Vec<Replacement>> {
    let id_col = required_str(answer, "id_col")?.trim();
    let time_col = required_str(answer, "time_col")?.trim();
    validate_python_expr(id_col)?;
    validate_python_expr(time_col)?;
    let func = call.field("function").context("missing call function")?;
    if func.kind() == "attribute" {
        let recv = func.field("object").context("missing lag receiver")?;
        let rewritten = if recv.kind() == "subscript" {
            let base = recv
                .field("value")
                .context("missing frame before subscript")?;
            let col = recv
                .field("subscript")
                .context("missing column subscript")?;
            format!(
                "{}.sort_values([{id_col}, {time_col}]).groupby({id_col})[{}]",
                base.text(),
                col.text()
            )
        } else {
            format!(
                "{}.sort_values([{id_col}, {time_col}]).groupby({id_col})",
                recv.text()
            )
        };
        return Ok(vec![Replacement {
            range: recv.range(),
            text: rewritten,
        }]);
    }
    let model = call
        .parent()
        .filter(|p| p.kind() == "assignment")
        .and_then(|a| a.field("left"))
        .map(|n| n.text().into_owned())
        .context("MLForecast call is not assigned to a model variable")?;
    let fit_call = tree
        .root()
        .dfs()
        .find(|n| {
            n.kind() == "call"
                && n.field("function").is_some_and(|f| {
                    f.kind() == "attribute"
                        && f.field("object").is_some_and(|o| o.text() == model)
                        && f.field("attribute").is_some_and(|a| a.text() == "fit")
                })
        })
        .context("cannot locate matching model.fit(...) call")?;
    let df_arg = syntax::keyword_arg(&fit_call, "df")
        .or_else(|| {
            fit_call.field("arguments").and_then(|a| {
                a.named_children()
                    .find(|c| c.kind() != "comment" && c.kind() != "keyword_argument")
            })
        })
        .context("missing dataframe argument in model.fit(...)")?;
    Ok(vec![Replacement {
        range: df_arg.range(),
        text: format!("{}.sort_values([{id_col}, {time_col}])", df_arg.text()),
    }])
}

fn apply_calendar_freq_lag(
    source: &str,
    call: &Node<'_>,
    answer: &PlanAnswer,
) -> Result<Vec<Replacement>> {
    let freq = required_str(answer, "freq")?.trim();
    validate_python_expr(freq)?;
    let func = call
        .field("function")
        .filter(|f| f.kind() == "attribute")
        .context("missing method attribute")?;
    let attr = func.field("attribute").context("missing method name")?;
    if matches!(attr.text().as_ref(), "shift" | "pct_change")
        && syntax::keyword_arg(call, "freq").is_none()
        && let Some(rep) = insert_kwarg_allowing_splat(call, source, "freq", freq)
    {
        return Ok(vec![rep]);
    }
    let recv = func.field("object").context("missing receiver")?;
    let pos = recv.range().end;
    Ok(vec![Replacement {
        range: pos..pos,
        text: format!(".asfreq({freq})"),
    }])
}

/// Details for adding `typing.NewType` declarations for ID parameters.
pub(crate) fn add_newtypes_details(node: &Node<'_>) -> (Vec<HoleSpec>, Value, Vec<Value>) {
    let params = collect_id_params(node);
    let mapping: Vec<Value> = params
        .iter()
        .map(|(p, ty)| json!({ "param": p, "type_name": pascal_case(p), "base_type": ty }))
        .collect();
    let holes = vec![HoleSpec {
        name: "types".to_owned(),
        kind: "newtype-list".to_owned(),
        choices: Vec::new(),
        default: Some(Value::Array(mapping.clone())),
    }];
    let candidates = vec![json!({ "types": mapping })];
    let ev = json!({ "id_parameters": params });
    (holes, ev, candidates)
}

/// Executes [`super::plan::FixPlanSpec::AddNewTypes`].
pub(crate) fn apply_add_newtypes(
    tree: &Root,
    source: &str,
    node: &Node<'_>,
    answer: &PlanAnswer,
) -> Result<Vec<Replacement>> {
    let entries = answer
        .params
        .get("types")
        .and_then(Value::as_array)
        .context("missing `types` array")?;
    ensure!(!entries.is_empty(), "`types` must not be empty");
    let mut edits = Vec::new();
    let needs_import = !tree.root().dfs().any(|n| {
        n.kind() == "import_from_statement"
            && n.field("module_name").is_some_and(|m| m.text() == "typing")
            && n.field_children("name").any(|i| i.text() == "NewType")
    });
    if needs_import {
        let pos = find_import_offset(tree, source);
        edits.push(Replacement {
            range: pos..pos,
            text: "from typing import NewType\n".to_owned(),
        });
    }
    let top = top_level_statement(node).context("function not inside a module statement")?;
    let mut defs = String::new();
    let mut param_map: BTreeMap<String, String> = BTreeMap::new();
    for entry in entries {
        let obj = entry.as_object().context("newtype entry must be object")?;
        let param = obj
            .get("param")
            .and_then(Value::as_str)
            .context("missing param")?;
        let type_name = obj
            .get("type_name")
            .and_then(Value::as_str)
            .context("missing type_name")?;
        let base_type = obj
            .get("base_type")
            .and_then(Value::as_str)
            .unwrap_or("str");
        validate_identifier(param)?;
        validate_identifier(type_name)?;
        validate_python_expr(base_type)?;
        let _ = writeln!(defs, "{type_name} = NewType(\"{type_name}\", {base_type})");
        param_map.insert(param.to_owned(), type_name.to_owned());
    }
    defs.push('\n');
    let insert_at = top.range().start;
    edits.push(Replacement {
        range: insert_at..insert_at,
        text: defs,
    });
    if let Some(params_node) = node.field("parameters") {
        for child in params_node.named_children() {
            if matches!(
                child.kind().as_ref(),
                "typed_parameter" | "typed_default_parameter"
            ) && let Some(pname) = child
                .field("name")
                .or_else(|| child.named_children().find(|c| c.kind() == "identifier"))
                && let Some(new_ty) = param_map.get(pname.text().as_ref())
                && let Some(ty_node) = child.field("type")
            {
                edits.push(Replacement {
                    range: ty_node.range(),
                    text: new_ty.clone(),
                });
            }
        }
    }
    Ok(edits)
}

fn collect_id_params(func: &Node<'_>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Some(params) = func.field("parameters") else {
        return out;
    };
    for child in params.named_children() {
        if !matches!(
            child.kind().as_ref(),
            "typed_parameter" | "typed_default_parameter"
        ) {
            continue;
        }
        let Some(name_node) = child
            .field("name")
            .or_else(|| child.named_children().find(|c| c.kind() == "identifier"))
        else {
            continue;
        };
        let name = name_node.text();
        let Some(ty_node) = child.field("type") else {
            continue;
        };
        let ty = ty_node.text();
        if (name == "id" || name.ends_with("_id")) && matches!(ty.as_ref(), "str" | "int") {
            out.push((name.into_owned(), ty.into_owned()));
        }
    }
    out
}

fn pascal_case(snake: &str) -> String {
    let mut out = String::new();
    for part in snake.split('_').filter(|s| !s.is_empty()) {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.push(first.to_ascii_uppercase());
            out.extend(chars);
        }
    }
    if out.is_empty() {
        "EntityId".to_owned()
    } else {
        out
    }
}

/// Details for replacing `dtype=pl.Categorical` with `dtype=pl.Enum([...])`.
pub(crate) fn enum_dtype_details(node: &Node<'_>) -> (Vec<HoleSpec>, Value, Vec<Value>) {
    let mut cats: Vec<String> = Vec::new();
    if let Some(call) = target_call(node) {
        for n in call.dfs() {
            if n.kind() == "string"
                && let Some(s) = syntax::python_string_literal(&n)
                && !cats.contains(&s)
            {
                cats.push(s);
            }
        }
    }
    if cats.is_empty() {
        cats.push("category_a".to_owned());
    }
    let holes = vec![HoleSpec {
        name: "categories".to_owned(),
        kind: "string-list".to_owned(),
        choices: Vec::new(),
        default: Some(json!(cats)),
    }];
    let candidates = vec![json!({ "categories": cats })];
    (holes, json!({ "inferred_categories": cats }), candidates)
}

/// Executes [`super::plan::FixPlanSpec::ReplaceKwargEnumDtype`].
pub(crate) fn apply_enum_dtype(node: &Node<'_>, answer: &PlanAnswer) -> Result<Vec<Replacement>> {
    let arr = answer
        .params
        .get("categories")
        .and_then(Value::as_array)
        .context("missing `categories` list")?;
    ensure!(
        !arr.is_empty(),
        "`categories` must contain at least one value"
    );
    let mut items = Vec::with_capacity(arr.len());
    for v in arr {
        let s = v.as_str().context("category entry must be string")?;
        items.push(format!("{s:?}"));
    }
    let call = target_call(node).context("matched node is not inside a call")?;
    let enum_expr = format!("pl.Enum([{}])", items.join(", "));
    let edit =
        replace_kwarg_value(&call, "dtype", &enum_expr).context("cannot find `dtype=` argument")?;
    Ok(vec![edit])
}

/// Details for casting one side of a mixed-dtype binary operation.
pub(crate) fn cast_binary_details(node: &Node<'_>) -> (Vec<HoleSpec>, Value, Vec<Value>) {
    let is_add = node.field("operator").is_some_and(|op| op.text() == "+");
    let dtypes = if is_add {
        vec![
            "pl.Float64".to_owned(),
            "pl.Int64".to_owned(),
            "pl.String".to_owned(),
        ]
    } else {
        vec!["pl.Float64".to_owned(), "pl.Int64".to_owned()]
    };
    let holes = vec![
        HoleSpec {
            name: "side".to_owned(),
            kind: "enum".to_owned(),
            choices: vec!["left".to_owned(), "right".to_owned()],
            default: Some(json!("left")),
        },
        HoleSpec {
            name: "dtype".to_owned(),
            kind: "enum".to_owned(),
            choices: dtypes,
            default: Some(json!("pl.Float64")),
        },
    ];
    let candidates = vec![json!({ "side": "left", "dtype": "pl.Float64" })];
    (
        holes,
        json!({ "expr": node.text().into_owned() }),
        candidates,
    )
}

/// Executes [`super::plan::FixPlanSpec::CastBinaryOperand`].
pub(crate) fn apply_cast_binary(node: &Node<'_>, answer: &PlanAnswer) -> Result<Vec<Replacement>> {
    let side = required_str(answer, "side")?.trim();
    let dtype = required_str(answer, "dtype")?.trim();
    ensure!(
        matches!(side, "left" | "right"),
        "side must be `left` or `right`"
    );
    validate_python_expr(dtype)?;
    let bin = if node.kind() == "binary_operator" {
        node.clone()
    } else {
        node.ancestors()
            .find(|a| a.kind() == "binary_operator")
            .context("matched node is not inside a binary_operator")?
    };
    let target = bin.field(side).context("missing binary operand")?;
    Ok(vec![Replacement {
        range: target.range(),
        text: format!("({}).cast({dtype})", target.text()),
    }])
}

/// Details for prepending a static message prefix to a dynamic f-string error.
pub(crate) fn prepend_prefix_details(node: &Node<'_>) -> (Vec<HoleSpec>, Value, Vec<Value>) {
    let holes = vec![HoleSpec {
        name: "prefix".to_owned(),
        kind: "static-string".to_owned(),
        choices: Vec::new(),
        default: Some(json!("Unexpected error: ")),
    }];
    let candidates = vec![json!({ "prefix": "Unexpected error: " })];
    (
        holes,
        json!({ "node": node.text().into_owned() }),
        candidates,
    )
}

/// Executes [`super::plan::FixPlanSpec::PrependStringPrefix`].
pub(crate) fn apply_prepend_prefix(
    node: &Node<'_>,
    answer: &PlanAnswer,
) -> Result<Vec<Replacement>> {
    let prefix = required_str(answer, "prefix")?;
    ensure!(
        !prefix.is_empty()
            && !prefix.contains('{')
            && !prefix.contains('}')
            && !prefix.contains('\n'),
        "prefix must be a non-empty single-line static string without braces"
    );
    let fstr = if node.kind() == "string" {
        node.clone()
    } else {
        node.dfs()
            .find(|n| n.kind() == "string")
            .context("cannot find f-string node")?
    };
    let start_tok = fstr
        .children()
        .find(|c| c.kind() == "string_start")
        .context("missing string_start token")?;
    let pos = start_tok.range().end;
    Ok(vec![Replacement {
        range: pos..pos,
        text: prefix.to_owned(),
    }])
}

/// Details for extracting a static lookup table for interpolated dynamic keys.
pub(crate) fn extract_lookup_details(node: &Node<'_>) -> (Vec<HoleSpec>, Value, Vec<Value>) {
    let entries = vec![json!({ "key": "default", "value": "resolved_key" })];
    let holes = vec![
        HoleSpec {
            name: "table_name".to_owned(),
            kind: "identifier".to_owned(),
            choices: Vec::new(),
            default: Some(json!("KEY_MAP")),
        },
        HoleSpec {
            name: "entries".to_owned(),
            kind: "entry-list".to_owned(),
            choices: Vec::new(),
            default: Some(json!(entries)),
        },
    ];
    let candidates = vec![json!({ "table_name": "KEY_MAP", "entries": entries })];
    (
        holes,
        json!({ "fstring": node.text().into_owned() }),
        candidates,
    )
}

/// Executes [`super::plan::FixPlanSpec::ExtractLookupTable`].
pub(crate) fn apply_extract_lookup(
    node: &Node<'_>,
    answer: &PlanAnswer,
) -> Result<Vec<Replacement>> {
    let table_name = required_str(answer, "table_name")?.trim();
    validate_identifier(table_name)?;
    let arr = answer
        .params
        .get("entries")
        .and_then(Value::as_array)
        .context("missing `entries` array")?;
    ensure!(!arr.is_empty(), "`entries` must not be empty");
    let top = top_level_statement(node).context("not inside a module statement")?;
    let fstr = node
        .dfs()
        .find(|n| n.kind() == "string")
        .context("cannot find interpolated string")?;
    let vars: Vec<String> = fstr
        .dfs()
        .filter(|n| n.kind() == "interpolation")
        .filter_map(|i| i.field("expression").map(|e| e.text().into_owned()))
        .collect();
    let key_expr = match vars.as_slice() {
        [] => "\"default\"".to_owned(),
        [one] => one.clone(),
        many => format!("({})", many.join(", ")),
    };
    let mut dict = format!("{table_name} = {{\n");
    for entry in arr {
        let obj = entry.as_object().context("entry must be object")?;
        let k = obj
            .get("key")
            .and_then(Value::as_str)
            .context("missing key")?;
        let v = obj
            .get("value")
            .and_then(Value::as_str)
            .context("missing value")?;
        let _ = writeln!(dict, "    {k:?}: {v:?},");
    }
    dict.push_str("}\n\n");
    let insert_at = top.range().start;
    Ok(vec![
        Replacement {
            range: insert_at..insert_at,
            text: dict,
        },
        Replacement {
            range: fstr.range(),
            text: format!("{table_name}[{key_expr}]"),
        },
    ])
}

/// Details for scaling one side of a unit-mismatched comparison.
pub(crate) fn scale_comparison_details(node: &Node<'_>) -> (Vec<HoleSpec>, Value, Vec<Value>) {
    let holes = vec![
        HoleSpec {
            name: "side".to_owned(),
            kind: "enum".to_owned(),
            choices: vec!["right".to_owned(), "left".to_owned()],
            default: Some(json!("right")),
        },
        HoleSpec {
            name: "factor".to_owned(),
            kind: "python-expr".to_owned(),
            choices: Vec::new(),
            default: Some(json!("1.0")),
        },
    ];
    let candidates = vec![json!({ "side": "right", "factor": "1.0" })];
    (
        holes,
        json!({ "comparison": node.text().into_owned() }),
        candidates,
    )
}

/// Executes [`super::plan::FixPlanSpec::ScaleComparisonSide`].
pub(crate) fn apply_scale_comparison(
    node: &Node<'_>,
    answer: &PlanAnswer,
) -> Result<Vec<Replacement>> {
    let side = required_str(answer, "side")?.trim();
    let factor = required_str(answer, "factor")?.trim();
    ensure!(
        matches!(side, "left" | "right"),
        "side must be `left` or `right`"
    );
    validate_python_expr(factor)?;
    let cmp = if node.kind() == "comparison_operator" {
        node.clone()
    } else {
        node.ancestors()
            .find(|a| a.kind() == "comparison_operator")
            .context("matched node is not a comparison_operator")?
    };
    let children: Vec<Node<'_>> = cmp.named_children().collect();
    ensure!(children.len() >= 2, "comparison needs two operands");
    let target = if side == "left" {
        &children[0]
    } else {
        &children[children.len() - 1]
    };
    Ok(vec![Replacement {
        range: target.range(),
        text: format!("({factor}) * ({})", target.text()),
    }])
}

/// Details for routing `sample_weight` through an `MLForecast` sklearn pipeline.
pub(crate) fn route_sample_weight_details(node: &Node<'_>) -> (Vec<HoleSpec>, Value, Vec<Value>) {
    let holes = vec![HoleSpec {
        name: "routing_scope".to_owned(),
        kind: "enum".to_owned(),
        choices: vec!["context".to_owned(), "global".to_owned()],
        default: Some(json!("context")),
    }];
    let candidates = vec![json!({ "routing_scope": "context" })];
    (
        holes,
        json!({ "call": node.text().into_owned() }),
        candidates,
    )
}

/// Executes [`super::plan::FixPlanSpec::RouteSampleWeight`].
pub(crate) fn apply_route_sample_weight(
    tree: &Root,
    source: &str,
    node: &Node<'_>,
    answer: &PlanAnswer,
) -> Result<Vec<Replacement>> {
    let scope = required_str(answer, "routing_scope")?.trim();
    ensure!(
        matches!(scope, "context" | "global"),
        "routing_scope must be `context` or `global`"
    );
    let stmt = enclosing_statement_node(node).context("cannot find enclosing statement")?;
    let indent = line_indent(source, stmt.range().start);
    let mut edits = Vec::new();
    let needs_import = !tree.root().dfs().any(|n| {
        n.kind() == "import_statement" && n.text().contains("sklearn")
            || n.kind() == "import_from_statement"
                && n.field("module_name")
                    .is_some_and(|m| m.text() == "sklearn")
    });
    if needs_import {
        let pos = find_import_offset(tree, source);
        edits.push(Replacement {
            range: pos..pos,
            text: "import sklearn\n".to_owned(),
        });
    }
    if scope == "global" {
        edits.push(Replacement {
            range: stmt.range().start..stmt.range().start,
            text: format!("sklearn.set_config(enable_metadata_routing=True)\n{indent}"),
        });
    } else {
        let stmt_text = &source[stmt.range()];
        let indented = stmt_text
            .lines()
            .map(|l| {
                if l.trim().is_empty() {
                    String::new()
                } else {
                    format!("{indent}    {}", l.trim_start())
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        edits.push(Replacement {
            range: stmt.range(),
            text: format!("with sklearn.config_context(enable_metadata_routing=True):\n{indented}"),
        });
    }
    Ok(edits)
}

/// Details for structured call-target rewrites (`shap.plots.bar`, `IV2SLS`, `mape`, `Bagging*`).
pub(crate) fn rewrite_call_target_details(
    node: &Node<'_>,
    mode: RewriteTargetMode,
    evidence: EvidenceKind,
) -> (Vec<HoleSpec>, Value, Vec<Value>) {
    let ranked = extract_expr_candidates(node, evidence);
    let (holes, cand) = match mode {
        RewriteTargetMode::ShapBarPlot => {
            let def = ranked
                .first()
                .cloned()
                .unwrap_or_else(|| "explanation".to_owned());
            (vec![expr_hole("expr", &def)], json!({ "expr": def }))
        }
        RewriteTargetMode::Iv2sls => (
            vec![
                expr_hole("exog", "exog"),
                expr_hole("endog", "endog"),
                expr_hole("instruments", "instruments"),
            ],
            json!({ "exog": "exog", "endog": "endog", "instruments": "instruments" }),
        ),
        RewriteTargetMode::ReplaceMapeMetric => (
            vec![HoleSpec {
                name: "metric".to_owned(),
                kind: "enum".to_owned(),
                choices: vec!["mae".to_owned(), "mase".to_owned(), "rmsse".to_owned()],
                default: Some(json!("mae")),
            }],
            json!({ "metric": "mae" }),
        ),
        RewriteTargetMode::BootstrapBagging => (
            vec![HoleSpec {
                name: "bagging_class".to_owned(),
                kind: "enum".to_owned(),
                choices: vec![
                    "BaggingRegressor".to_owned(),
                    "BaggingClassifier".to_owned(),
                ],
                default: Some(json!("BaggingRegressor")),
            }],
            json!({ "bagging_class": "BaggingRegressor" }),
        ),
        RewriteTargetMode::WaldTestRestrictions => (
            vec![expr_hole("restrictions", "\"x1 = 0\"")],
            json!({ "restrictions": "\"x1 = 0\"" }),
        ),
    };
    (
        holes,
        json!({ "mode": mode, "ranked_variables": ranked }),
        vec![cand],
    )
}

/// Executes [`super::plan::FixPlanSpec::RewriteCallTarget`].
pub(crate) fn apply_rewrite_call_target(
    tree: &Root,
    source: &str,
    node: &Node<'_>,
    mode: RewriteTargetMode,
    answer: &PlanAnswer,
) -> Result<Vec<Replacement>> {
    match mode {
        RewriteTargetMode::ShapBarPlot => apply_shap_bar_plot(node, answer),
        RewriteTargetMode::Iv2sls => apply_iv2sls(tree, source, node, answer),
        RewriteTargetMode::ReplaceMapeMetric => apply_replace_mape(node, answer),
        RewriteTargetMode::BootstrapBagging => apply_bootstrap_bagging(tree, source, node, answer),
        RewriteTargetMode::WaldTestRestrictions => apply_wald_test_restrictions(node, answer),
    }
}

fn apply_wald_test_restrictions(node: &Node<'_>, answer: &PlanAnswer) -> Result<Vec<Replacement>> {
    let restrictions = required_str(answer, "restrictions")?.trim();
    validate_python_expr(restrictions)?;
    let call = target_call(node).context("not inside a call")?;
    let recv = call
        .field("function")
        .filter(|f| f.kind() == "attribute")
        .and_then(|f| f.field("object"))
        .context("missing model receiver before .compare_f_test")?;
    Ok(vec![Replacement {
        range: call.range(),
        text: format!("{}.wald_test({restrictions}, scalar=True)", recv.text()),
    }])
}

fn apply_shap_bar_plot(node: &Node<'_>, answer: &PlanAnswer) -> Result<Vec<Replacement>> {
    let expr = required_str(answer, "expr")?.trim();
    validate_python_expr(expr)?;
    let call = target_call(node).context("not inside a call")?;
    let mut extra = Vec::new();
    if let Some(args) = call.field("arguments") {
        for item in args.named_children() {
            if item.kind() == "keyword_argument"
                && item
                    .field("name")
                    .is_some_and(|n| matches!(n.text().as_ref(), "max_display" | "show"))
            {
                extra.push(item.text().into_owned());
            }
        }
    }
    let suffix = if extra.is_empty() {
        String::new()
    } else {
        format!(", {}", extra.join(", "))
    };
    Ok(vec![Replacement {
        range: call.range(),
        text: format!("shap.plots.bar({expr}{suffix})"),
    }])
}

fn apply_iv2sls(
    tree: &Root,
    source: &str,
    node: &Node<'_>,
    answer: &PlanAnswer,
) -> Result<Vec<Replacement>> {
    let exog = required_str(answer, "exog")?.trim();
    let endog = required_str(answer, "endog")?.trim();
    let instruments = required_str(answer, "instruments")?.trim();
    validate_python_expr(exog)?;
    validate_python_expr(endog)?;
    validate_python_expr(instruments)?;
    let call = target_call(node).context("not inside a call")?;
    let dep = call
        .field("arguments")
        .and_then(|a| a.named_children().find(|c| c.kind() != "comment"))
        .map(|n| n.text().into_owned())
        .context("missing dependent argument")?;
    let mut edits = Vec::new();
    if !source.contains("IV2SLS") {
        let pos = find_import_offset(tree, source);
        edits.push(Replacement {
            range: pos..pos,
            text: "from linearmodels.iv import IV2SLS\n".to_owned(),
        });
    }
    edits.push(Replacement {
        range: call.range(),
        text: format!("IV2SLS({dep}, {exog}, {endog}, {instruments})"),
    });
    Ok(edits)
}

fn apply_replace_mape(node: &Node<'_>, answer: &PlanAnswer) -> Result<Vec<Replacement>> {
    let metric = required_str(answer, "metric")?.trim();
    ensure!(
        matches!(metric, "mae" | "mase" | "rmsse"),
        "unsupported metric `{metric}`"
    );
    let target = node
        .dfs()
        .find(|n| n.kind() == "identifier" && n.text() == "mape")
        .context("cannot locate `mape` identifier")?;
    Ok(vec![Replacement {
        range: target.range(),
        text: metric.to_owned(),
    }])
}

fn apply_bootstrap_bagging(
    tree: &Root,
    source: &str,
    node: &Node<'_>,
    answer: &PlanAnswer,
) -> Result<Vec<Replacement>> {
    let cls = required_str(answer, "bagging_class")?.trim();
    ensure!(
        matches!(cls, "BaggingRegressor" | "BaggingClassifier"),
        "bagging_class must be BaggingRegressor or BaggingClassifier"
    );
    let mut edits = Vec::new();
    if !source.contains(cls) {
        let pos = find_import_offset(tree, source);
        edits.push(Replacement {
            range: pos..pos,
            text: format!("from sklearn.ensemble import {cls}\n"),
        });
    }
    let fit_call = node
        .dfs()
        .find(|n| {
            n.kind() == "call"
                && n.field("function").is_some_and(|f| {
                    f.kind() == "attribute"
                        && f.field("attribute").is_some_and(|a| a.text() == "fit")
                })
        })
        .context("cannot find .fit(...) inside bootstrap loop")?;
    let range_arg = node
        .dfs()
        .find(|n| n.kind() == "call" && n.field("function").is_some_and(|f| f.text() == "range"))
        .and_then(|c| c.field("arguments"))
        .and_then(|a| a.named_children().find(|c| c.kind() != "comment"))
        .map_or_else(|| "100".to_owned(), |n| n.text().into_owned());
    let est = fit_call
        .field("function")
        .and_then(|f| f.field("object"))
        .map(|o| o.text().into_owned())
        .context("missing estimator in .fit")?;
    edits.push(Replacement {
        range: node.range(),
        text: format!(
            "{cls}(estimator={est}, n_estimators={range_arg}, bootstrap=True, n_jobs=-1)"
        ),
    });
    Ok(edits)
}

/// Details for renaming a declared symbol across the file/workspace.
pub(crate) fn rename_symbol_details(node: &Node<'_>) -> (Vec<HoleSpec>, Value, Vec<Value>) {
    let old = if node.kind() == "function_definition" || node.kind() == "class_definition" {
        node.field("name")
            .map_or_else(|| node.text().into_owned(), |n| n.text().into_owned())
    } else {
        node.text().into_owned()
    };
    let holes = vec![HoleSpec {
        name: "new_name".to_owned(),
        kind: "identifier".to_owned(),
        choices: Vec::new(),
        default: None,
    }];
    (holes, json!({ "current_name": old }), Vec::new())
}

/// Executes [`super::plan::FixPlanSpec::RenameSymbol`] in a single file.
pub(crate) fn apply_rename_symbol(
    tree: &Root,
    node: &Node<'_>,
    answer: &PlanAnswer,
) -> Result<Vec<Replacement>> {
    let new_name = required_str(answer, "new_name")?.trim();
    if node.kind() == "string" {
        ensure!(
            !new_name.is_empty() && !new_name.contains('\n'),
            "invalid literal name"
        );
        return Ok(vec![Replacement {
            range: node.range(),
            text: format!("{new_name:?}"),
        }]);
    }
    validate_identifier(new_name)?;
    let name_node = if matches!(
        node.kind().as_ref(),
        "function_definition" | "class_definition"
    ) {
        node.field("name").context("missing definition name")?
    } else {
        node.clone()
    };
    ensure!(
        name_node.kind() == "identifier",
        "cannot rename non-identifier node `{}`",
        name_node.kind()
    );
    let old = name_node.text();
    ensure!(
        new_name != old.as_ref(),
        "new_name `{new_name}` must differ from `{old}`"
    );
    ensure!(
        !crate::codemod::python_workspace::dynamic(tree),
        "refusing to rename `{old}` in file with syntax errors or dynamic scope access"
    );
    let owner_scope = single_file_rename_owner(&name_node, &old)?;
    let owner_id = owner_scope.node_id();
    let mut seen: BTreeSet<usize> = BTreeSet::new();
    let mut edits = Vec::new();
    for ident in owner_scope.dfs() {
        if ident.kind() != "identifier"
            || !is_in_scope(&ident, &owner_scope)
            || crate::codemod::python_workspace::label(&ident)
        {
            continue;
        }
        if crate::codemod::python_workspace::imported_name(&ident)
            && !crate::names::is_bound(&ident)
        {
            continue;
        }
        let mut inner_scopes = enclosing_scopes(&ident, Some(owner_id));
        if is_walrus_target(&ident) {
            let skip = inner_scopes
                .iter()
                .take_while(|scope| is_comprehension_kind(&scope.kind()))
                .count();
            inner_scopes.drain(..skip);
        }
        if ident
            .parent()
            .is_some_and(|p| matches!(p.kind().as_ref(), "global_statement" | "nonlocal_statement"))
        {
            if ident.text() == old {
                bail!("`{old}` is declared global/nonlocal and cannot be renamed safely");
            }
            if ident.text() == new_name
                && (inner_scopes.is_empty()
                    || ident
                        .parent()
                        .is_some_and(|p| p.kind() == "nonlocal_statement"))
            {
                bail!(
                    "renaming `{old}` to `{new_name}` conflicts with a global/nonlocal declaration"
                );
            }
            continue;
        }
        if ident.text() == new_name {
            if inner_scopes.is_empty() {
                bail!(
                    "renaming `{old}` to `{new_name}` collides with existing `{new_name}` in the same scope"
                );
            }
            let shadowed_inner = inner_scopes.iter().enumerate().any(|(idx, scope)| {
                if scope.kind() == "class_definition" {
                    idx == 0
                        && crate::names::is_bound(&ident)
                        && local_scope_directly_binds(scope, new_name)
                } else {
                    local_scope_directly_binds(scope, new_name)
                }
            });
            if !shadowed_inner {
                bail!(
                    "renaming `{old}` to `{new_name}` would capture `{new_name}` referenced in a nested scope"
                );
            }
            continue;
        }
        if ident.text() != old {
            continue;
        }
        if inner_scopes.is_empty() {
            ensure!(
                !crate::codemod::python_workspace::imported_name(&ident),
                "refusing to rename imported binding `{old}` in single-file mode"
            );
            if seen.insert(ident.range().start) {
                edits.push(Replacement {
                    range: ident.range(),
                    text: new_name.to_owned(),
                });
            }
            continue;
        }
        let mut shadowed = false;
        let mut captured_new = false;
        for (idx, scope) in inner_scopes.iter().enumerate() {
            if scope.kind() == "class_definition" {
                if idx == 0 {
                    if local_scope_directly_binds(scope, &old) {
                        bail!("class body may read `{old}` before binding it");
                    }
                    if local_scope_directly_binds(scope, new_name) {
                        captured_new = true;
                    }
                }
                continue;
            }
            if local_scope_directly_binds(scope, &old) {
                shadowed = true;
                break;
            }
            if local_scope_directly_binds(scope, new_name) {
                captured_new = true;
            }
        }
        if !shadowed {
            ensure!(
                !captured_new,
                "renaming `{old}` to `{new_name}` would be captured by a local `{new_name}` binding"
            );
            ensure!(
                !crate::codemod::python_workspace::imported_name(&ident),
                "refusing to rename imported binding `{old}` in single-file mode"
            );
            if seen.insert(ident.range().start) {
                edits.push(Replacement {
                    range: ident.range(),
                    text: new_name.to_owned(),
                });
            }
        }
    }
    if edits.is_empty() {
        bail!("no occurrences of `{old}` found");
    }
    Ok(edits)
}

fn is_comprehension_kind(kind: &str) -> bool {
    matches!(
        kind,
        "list_comprehension"
            | "set_comprehension"
            | "dictionary_comprehension"
            | "generator_expression"
    )
}

fn is_walrus_target(ident: &Node<'_>) -> bool {
    ident.parent().is_some_and(|p| {
        p.kind() == "named_expression"
            && p.field("name")
                .is_some_and(|name| name.node_id() == ident.node_id())
    })
}

fn parameter_binding_owner<'t>(ident: &Node<'t>) -> Option<(Node<'t>, bool)> {
    let mut current = ident.clone();
    let mut is_splat = false;
    loop {
        let parent = current.parent()?;
        match parent.kind().as_ref() {
            "parameters" | "lambda_parameters" => {
                let owner = parent.parent()?;
                if !matches!(owner.kind().as_ref(), "function_definition" | "lambda") {
                    return None;
                }
                let positional_only = parent.children().any(|sibling| {
                    sibling.kind() == "positional_separator"
                        && sibling.range().start >= current.range().end
                });
                return Some((owner, !is_splat && !positional_only));
            }
            "typed_parameter" => {
                if parent
                    .child(0)
                    .is_none_or(|first| first.node_id() != current.node_id())
                {
                    return None;
                }
                current = parent;
            }
            "default_parameter" | "typed_default_parameter" => {
                if parent
                    .field("name")
                    .is_none_or(|name| name.node_id() != current.node_id())
                {
                    return None;
                }
                current = parent;
            }
            "list_splat_pattern" | "dictionary_splat_pattern" => {
                is_splat = true;
                current = parent;
            }
            _ => return None,
        }
    }
}

fn is_in_scope(ident: &Node<'_>, scope: &Node<'_>) -> bool {
    match scope.kind().as_ref() {
        "function_definition" | "lambda" => {
            scope.field("body").is_some_and(|body| {
                body.range().start <= ident.range().start && ident.range().end <= body.range().end
            }) || parameter_binding_owner(ident)
                .is_some_and(|(owner, _)| owner.node_id() == scope.node_id())
        }
        "class_definition" => scope.field("body").is_some_and(|body| {
            body.range().start <= ident.range().start && ident.range().end <= body.range().end
        }),
        kind if is_comprehension_kind(kind) => {
            scope.range().start <= ident.range().start
                && ident.range().end <= scope.range().end
                && !scope
                    .named_children()
                    .find(|c| c.kind() == "for_in_clause")
                    .and_then(|clause| clause.field("right"))
                    .is_some_and(|right| {
                        right.range().start <= ident.range().start
                            && ident.range().end <= right.range().end
                    })
        }
        _ => false,
    }
}

fn enclosing_scopes<'t>(ident: &Node<'t>, stop_at: Option<usize>) -> Vec<Node<'t>> {
    let mut scopes = Vec::new();
    let mut current = ident.clone();
    while let Some(parent) = current.parent() {
        if stop_at.is_some_and(|id| parent.node_id() == id) {
            break;
        }
        if matches!(
            parent.kind().as_ref(),
            "function_definition"
                | "lambda"
                | "class_definition"
                | "list_comprehension"
                | "set_comprehension"
                | "dictionary_comprehension"
                | "generator_expression"
        ) && is_in_scope(ident, &parent)
        {
            scopes.push(parent.clone());
        }
        current = parent;
    }
    scopes
}

fn single_file_rename_owner<'t>(name_node: &Node<'t>, old: &str) -> Result<Node<'t>> {
    if let Some((owner, keyword_addressable)) = parameter_binding_owner(name_node) {
        ensure!(
            !keyword_addressable,
            "refusing to rename parameter `{old}` in single-file mode: callers may pass it by keyword"
        );
        return Ok(owner);
    }
    ensure!(
        !crate::codemod::python_workspace::imported_name(name_node),
        "refusing to rename imported binding `{old}` in single-file mode"
    );
    ensure!(
        !name_node.parent().is_some_and(|p| {
            matches!(
                p.kind().as_ref(),
                "global_statement" | "nonlocal_statement" | "delete_statement"
            )
        }),
        "refusing to rename `{old}` from a global, nonlocal, or delete statement"
    );
    ensure!(
        crate::names::is_bound(name_node),
        "refusing to rename `{old}`: target is not a local declaration"
    );
    if let Some(def) = name_node.parent().filter(|p| {
        matches!(
            p.kind().as_ref(),
            "function_definition" | "class_definition"
        ) && p
            .field("name")
            .is_some_and(|n| n.node_id() == name_node.node_id())
    }) {
        ensure!(
            def.parent()
                .is_none_or(|p| p.kind() != "decorated_definition"),
            "refusing to rename decorated definition `{old}` in single-file mode"
        );
    }
    let owner = enclosing_scopes(name_node, None)
        .into_iter()
        .find(|scope| !(is_walrus_target(name_node) && is_comprehension_kind(&scope.kind())));
    match owner {
        None => bail!("refusing to rename module-level symbol `{old}` in single-file mode"),
        Some(scope) if scope.kind() == "class_definition" => {
            bail!("refusing to rename class member `{old}` in single-file mode")
        }
        Some(scope) => Ok(scope),
    }
}

fn local_scope_directly_binds(scope: &Node<'_>, name: &str) -> bool {
    let scope_id = scope.node_id();
    for node in scope.dfs() {
        if node.kind() != "identifier"
            || node.text() != name
            || crate::codemod::python_workspace::label(&node)
            || !is_in_scope(&node, scope)
        {
            continue;
        }
        if node
            .parent()
            .is_some_and(|p| matches!(p.kind().as_ref(), "global_statement" | "nonlocal_statement"))
        {
            continue;
        }
        let is_binding = crate::names::is_bound(&node) || parameter_binding_owner(&node).is_some();
        if !is_binding {
            continue;
        }
        let owner = enclosing_scopes(&node, None)
            .into_iter()
            .find(|anc| !(is_walrus_target(&node) && is_comprehension_kind(&anc.kind())));
        if owner.is_some_and(|anc| anc.node_id() == scope_id) {
            return true;
        }
    }
    false
}

fn enclosing_statement_node<'t>(node: &Node<'t>) -> Option<Node<'t>> {
    node.ancestors()
        .chain(std::iter::once(node.clone()))
        .find(|n| {
            matches!(
                n.kind().as_ref(),
                "expression_statement"
                    | "return_statement"
                    | "for_statement"
                    | "with_statement"
                    | "import_statement"
                    | "import_from_statement"
            ) && n
                .parent()
                .is_some_and(|p| matches!(p.kind().as_ref(), "block" | "module"))
        })
}

pub(crate) fn line_indent(source: &str, offset: usize) -> &str {
    let start = source[..offset].rfind('\n').map_or(0, |p| p + 1);
    let prefix = &source[start..offset];
    let n = prefix
        .bytes()
        .take_while(|b| *b == b' ' || *b == b'\t')
        .count();
    &prefix[..n]
}
