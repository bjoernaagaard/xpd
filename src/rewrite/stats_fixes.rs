//! Structural Python autofixes for statsmodels, statsforecast, ARCH, and diagnostic rules.

use super::call_edit::{replace_kwarg_value, target_call};
use super::python_edit::{
    block_stmts, full_stmt_removal_range, inside_deferred_expr, is_empty_list_init,
    non_comment_children, parse_append_call, parse_step1_range, positional_args, prev_stmt,
    upsert_kwarg, validate_edits,
};
use super::scope::{fresh_name, indent_of, replace_ranges};
use crate::names::{FileIndex, is_identifier_named, statement_around};
use crate::syntax::{Node, keyword_arg};
use crate::text_edit::Replacement;

/// Rewrites `statsmodels` `OLS`/`ols` (including `.from_formula`) to `WLS`/`wls`.
pub(super) fn statsmodels_ols_to_wls(matched: &Node<'_>) -> Option<Vec<Replacement>> {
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
    validate_edits(vec![edit])
}

/// Upserts `functional=` in `model_diagnostics.decompose()` for known `scikit-learn` scoring functions.
pub(super) fn model_diag_known_functional(
    matched: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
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
    validate_edits(vec![upsert_kwarg(&call, source, "functional", functional)?])
}

/// Rewrites `rescale=True` to `rescale=False` in `arch` volatility model constructors.
pub(super) fn arch_rescaled_units(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    validate_edits(vec![replace_kwarg_value(&call, "rescale", "False")?])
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

/// Inserts `.compute()` before reading results on an `arch` comparison object, hoisting inline calls.
pub(super) fn arch_insert_compute(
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
        return validate_edits(vec![Replacement {
            range: target_pos..target_pos,
            text: format!("{name}.compute()\n{target_indent}"),
        }]);
    }
    if obj.kind() == "call" {
        let tmp = fresh_name(index, "comparison");
        return validate_edits(vec![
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

/// Converts percentage numeric quantiles in `(1, 100]` to `[0, 1]` fractions.
pub(super) fn quantile_percent_to_fraction(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let val =
        keyword_arg(&call, "default_quantiles").or_else(|| keyword_arg(&call, "quantiles"))?;
    match val.kind().as_ref() {
        "integer" | "float" => {
            let (num, converted) = divide_decimal_by_100(&val.text())?;
            if num <= 1.0 {
                return None;
            }
            validate_edits(vec![Replacement {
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
            validate_edits(edits)
        }
        _ => None,
    }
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

/// Sets `fitted=True` on the preceding `StatsForecast.forecast(...)` call.
pub(super) fn statsforecast_add_fitted(
    matched: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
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
    validate_edits(vec![upsert_kwarg(
        &forecast_call,
        source,
        "fitted",
        "True",
    )?])
}

/// Rewrites `arch/forecast-per-origin` loops and comprehensions into a single forecast slice.
pub(super) fn arch_forecast_per_origin(
    matched: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let start_val = keyword_arg(matched, "start")?;
    if start_val.kind() != "identifier" {
        return None;
    }
    let loop_var = start_val.text().into_owned();
    let container = matched
        .ancestors()
        .find(|n| matches!(n.kind().as_ref(), "for_statement" | "list_comprehension"))?;
    if container.kind() == "list_comprehension" {
        return arch_rewrite_comp(matched, &container, &start_val, &loop_var, source);
    }
    arch_rewrite_for(matched, &container, &start_val, &loop_var, source)
}

/// Rewrites a list comprehension calling `.forecast(..., start=i)` per origin.
fn arch_rewrite_comp(
    matched: &Node<'_>,
    comp: &Node<'_>,
    start_val: &Node<'_>,
    loop_var: &str,
    source: &str,
) -> Option<Vec<Replacement>> {
    let clauses: Vec<Node<'_>> = comp
        .named_children()
        .filter(|n| matches!(n.kind().as_ref(), "for_in_clause" | "if_clause"))
        .collect();
    if clauses.len() != 1 || clauses[0].kind() != "for_in_clause" {
        return None;
    }
    let clause = &clauses[0];
    if clause.field("left")?.text() != loop_var {
        return None;
    }
    let (start_expr, count_expr) = parse_step1_range(&clause.field("right")?)?;
    let elem = comp.field("body")?;
    let single =
        arch_build_slice_expr(matched, &elem, start_val, &start_expr, &count_expr, source)?;
    Some(vec![Replacement {
        range: comp.range(),
        text: single,
    }])
}

/// Rewrites an append `for` loop calling `.forecast(..., start=i)` per origin.
fn arch_rewrite_for(
    matched: &Node<'_>,
    for_stmt: &Node<'_>,
    start_val: &Node<'_>,
    loop_var: &str,
    source: &str,
) -> Option<Vec<Replacement>> {
    if for_stmt.field("left")?.text() != loop_var {
        return None;
    }
    let (start_expr, count_expr) = parse_step1_range(&for_stmt.field("right")?)?;
    let stmts = block_stmts(&for_stmt.field("body")?);
    if stmts.len() != 1 || stmts[0].kind() != "expression_statement" {
        return None;
    }
    let append_call = stmts[0].named_children().next()?;
    let (acc_name, elem) = parse_append_call(&append_call)?;
    let single =
        arch_build_slice_expr(matched, &elem, start_val, &start_expr, &count_expr, source)?;
    let mut edits = Vec::new();
    let replacement = if let Some(prev) = prev_stmt(for_stmt)
        && is_empty_list_init(&prev, &acc_name)
    {
        edits.push(Replacement {
            range: full_stmt_removal_range(source, &prev)?,
            text: String::new(),
        });
        format!("{acc_name} = {single}")
    } else {
        format!("{acc_name}.extend({single})")
    };
    edits.push(Replacement {
        range: for_stmt.range(),
        text: replacement,
    });
    Some(edits)
}

/// Converts a per-origin `forecast(..., start=i)...` expression into a single sliced call.
fn arch_build_slice_expr(
    matched: &Node<'_>,
    elem: &Node<'_>,
    start_val: &Node<'_>,
    start_expr: &str,
    count_expr: &str,
    source: &str,
) -> Option<String> {
    if elem.range().start != matched.range().start || elem.range().end < matched.range().end {
        return None;
    }
    let call_text = replace_ranges(
        source,
        matched.range(),
        &[(start_val.range(), start_expr.to_owned())],
    );
    let suffix = source[matched.range().end..elem.range().end].trim();
    if suffix.is_empty() {
        return Some(call_text);
    }
    if let Some(mid) = suffix.strip_suffix(".iloc[0].tolist()") {
        return Some(format!(
            "{call_text}{mid}.iloc[:{count_expr}].values.tolist()"
        ));
    }
    if let Some(mid) = suffix.strip_suffix(".iloc[0]") {
        return Some(format!("{call_text}{mid}.iloc[:{count_expr}]"));
    }
    None
}
