//! Structural Python autofixes for statsmodels, statsforecast, ARCH, and diagnostic rules.

use xpd_fix::Edit;
use xpd_fix::build::CallEditor;
use xpd_fix::edit::{delete, insert, replace};
use xpd_fix::scope::indent_of;
use xpd_python::authoring::fresh_name;
use xpd_python::query::keyword_arg;
use xpd_python::{PyNode, SynField, SynKind};

use super::common::{
    block_stmts, full_stmt_removal_range, inside_deferred_expr, is_empty_list_init,
    is_identifier_named, non_comment_children, parse_append_call, parse_step1_range,
    positional_args, prev_stmt, replace_ranges, statement_around, validate_edits,
};

/// Rewrites `statsmodels` `OLS`/`ols` (including `.from_formula`) to `WLS`/`wls`.
pub fn statsmodels_ols_to_wls(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let editor = CallEditor::around(matched)?;
    let func = editor.callee()?;
    let edit = match func.kind() {
        SynKind::Identifier => match func.text() {
            "OLS" => replace(func.range(), "WLS"),
            "ols" => replace(func.range(), "wls"),
            _ => return None,
        },
        SynKind::Attribute => {
            let attr = func.field(SynField::Attribute)?;
            match attr.text() {
                "OLS" => replace(attr.range(), "WLS"),
                "ols" => replace(attr.range(), "wls"),
                "from_formula" => {
                    let obj = func.field(SynField::Object)?;
                    match obj.kind() {
                        SynKind::Identifier if obj.text() == "OLS" => replace(obj.range(), "WLS"),
                        SynKind::Attribute => {
                            let inner = obj.field(SynField::Attribute)?;
                            let target = match inner.text() {
                                "OLS" => "WLS",
                                "ols" => "wls",
                                _ => return None,
                            };
                            replace(inner.range(), target)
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

/// Upserts `functional=` in `model_diagnostics.decompose()` for known `scikit-learn` scoring
/// functions.
pub fn model_diag_known_functional(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let editor = CallEditor::around(matched)?;
    let scoring = editor.value("scoring_function")?;
    let leaf = match scoring.kind() {
        SynKind::Identifier => scoring.text(),
        SynKind::Attribute => scoring.field(SynField::Attribute)?.text(),
        _ => return None,
    };
    let functional = match leaf {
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
    validate_edits(vec![editor.upsert_keyword("functional", functional)?])
}

/// Rewrites `rescale=True` to `rescale=False` in `arch` volatility model constructors.
pub fn arch_rescaled_units(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let editor = CallEditor::around(matched)?;
    validate_edits(vec![editor.set_value("rescale", "False")?])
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

/// Inserts `.compute()` before reading results on an `arch` comparison object, hoisting inline
/// calls.
pub fn arch_insert_compute(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    if matched.kind() != SynKind::Attribute {
        return None;
    }
    let obj = matched.field(SynField::Object)?;
    let stmt = statement_around(matched)?;
    if !matches!(
        stmt.kind(),
        SynKind::ExpressionStatement | SynKind::ReturnStatement
    ) || inside_deferred_expr(matched, stmt)
    {
        return None;
    }
    let indent = indent_of(stmt)?;
    let insert_at = stmt.range().start;
    if obj.kind() == SynKind::Identifier {
        let name = obj.text();
        let first_read_stmt = stmt
            .prev_all()
            .filter(|earlier| {
                earlier.dfs().any(|node| {
                    node.kind() == SynKind::Attribute
                        && node
                            .field(SynField::Object)
                            .is_some_and(|o| is_identifier_named(o, name))
                        && node
                            .field(SynField::Attribute)
                            .is_some_and(|a| is_arch_result_attr(a.text()))
                })
            })
            .last();
        let target_stmt = first_read_stmt.unwrap_or(stmt);
        let target_indent = indent_of(target_stmt)?;
        let target_pos = target_stmt.range().start;
        return validate_edits(vec![insert(
            target_pos,
            format!("{name}.compute()\n{target_indent}"),
        )]);
    }
    if obj.kind() == SynKind::Call {
        let tmp = fresh_name(matched, "comparison");
        return validate_edits(vec![
            insert(
                insert_at,
                format!("{tmp} = {}\n{indent}{tmp}.compute()\n{indent}", obj.text()),
            ),
            replace(obj.range(), tmp),
        ]);
    }
    None
}

/// Divides a non-negative decimal literal in `[0, 100]` by `100` using exact decimal digit
/// shifting.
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
pub fn quantile_percent_to_fraction(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let editor = CallEditor::around(matched)?;
    let val = editor
        .value("default_quantiles")
        .or_else(|| editor.value("quantiles"))?;
    match val.kind() {
        SynKind::Integer | SynKind::Float => {
            let (num, converted) = divide_decimal_by_100(val.text())?;
            if num <= 1.0 {
                return None;
            }
            validate_edits(vec![replace(val.range(), converted)])
        }
        SynKind::List | SynKind::Tuple => {
            let elems = non_comment_children(val);
            if elems.is_empty() {
                return None;
            }
            let mut parsed = Vec::with_capacity(elems.len());
            let mut any_gt_one = false;
            let mut any_fractional_unit = false;
            for elem in elems {
                if !matches!(elem.kind(), SynKind::Integer | SynKind::Float) {
                    return None;
                }
                let (num, converted) = divide_decimal_by_100(elem.text())?;
                if num > 1.0 {
                    any_gt_one = true;
                } else if num > 0.0 && elem.kind() == SynKind::Float {
                    any_fractional_unit = true;
                }
                parsed.push((elem.range(), converted));
            }
            if !any_gt_one || any_fractional_unit {
                return None;
            }
            let edits = parsed
                .into_iter()
                .map(|(range, text)| replace(range, text))
                .collect();
            validate_edits(edits)
        }
        _ => None,
    }
}

/// Finds the nearest earlier `obj_name.forecast(...)` call before `statement` in the same scope.
fn find_preceding_forecast<'t>(statement: PyNode<'t>, obj_name: &str) -> Option<PyNode<'t>> {
    let mut current = statement;
    loop {
        for earlier in current.prev_all() {
            if earlier.kind() != SynKind::ExpressionStatement {
                continue;
            }
            let Some(inner) = earlier.named_children().next() else {
                continue;
            };
            let candidate = if inner.kind() == SynKind::Assignment {
                inner.field(SynField::Right)
            } else {
                Some(inner)
            };
            if let Some(call) = candidate
                && call.kind() == SynKind::Call
                && let Some(func) = call.field(SynField::Function)
                && func.kind() == SynKind::Attribute
                && func
                    .field(SynField::Attribute)
                    .is_some_and(|a| a.text() == "forecast")
                && func
                    .field(SynField::Object)
                    .is_some_and(|o| is_identifier_named(o, obj_name))
            {
                return Some(call);
            }
        }
        let parent_block = current.parent()?;
        let owner = parent_block.parent()?;
        if matches!(
            owner.kind(),
            SynKind::FunctionDefinition | SynKind::ClassDefinition | SynKind::Module
        ) {
            return None;
        }
        current = statement_around(owner)?;
    }
}

/// Sets `fitted=True` on the preceding `StatsForecast.forecast(...)` call.
pub fn statsforecast_add_fitted(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let editor = CallEditor::around(matched)?;
    let func = editor.callee()?;
    if func.kind() != SynKind::Attribute
        || func.field(SynField::Attribute)?.text() != "forecast_fitted_values"
    {
        return None;
    }
    let obj = func.field(SynField::Object)?;
    if obj.kind() != SynKind::Identifier {
        return None;
    }
    let stmt = statement_around(editor.call())?;
    let forecast_call = find_preceding_forecast(stmt, obj.text())?;
    let args = forecast_call.field(SynField::Arguments)?;
    let items = non_comment_children(args);
    if items
        .iter()
        .any(|item| matches!(item.kind(), SynKind::ListSplat | SynKind::DictionarySplat))
        || positional_args(&items).len() >= 3
    {
        return None;
    }
    let forecast_editor = CallEditor::new(forecast_call)?;
    validate_edits(vec![forecast_editor.upsert_keyword("fitted", "True")?])
}

/// Rewrites `arch/forecast-per-origin` loops and comprehensions into a single forecast slice.
pub fn arch_forecast_per_origin(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let start_val = keyword_arg(matched, "start")?;
    if start_val.kind() != SynKind::Identifier {
        return None;
    }
    let loop_var = start_val.text();
    let container = matched
        .ancestors()
        .find(|n| matches!(n.kind(), SynKind::ForStatement | SynKind::ListComprehension))?;
    if container.kind() == SynKind::ListComprehension {
        return arch_rewrite_comp(matched, container, start_val, loop_var);
    }
    arch_rewrite_for(matched, container, start_val, loop_var)
}

/// Rewrites a list comprehension calling `.forecast(..., start=i)` per origin.
fn arch_rewrite_comp(
    matched: PyNode<'_>,
    comp: PyNode<'_>,
    start_val: PyNode<'_>,
    loop_var: &str,
) -> Option<Vec<Edit>> {
    let clauses: Vec<PyNode<'_>> = comp
        .named_children()
        .filter(|n| matches!(n.kind(), SynKind::ForInClause | SynKind::IfClause))
        .collect();
    if clauses.len() != 1 || clauses[0].kind() != SynKind::ForInClause {
        return None;
    }
    let clause = clauses[0];
    if clause.field(SynField::Left)?.text() != loop_var {
        return None;
    }
    let (start_expr, count_expr) = parse_step1_range(clause.field(SynField::Right)?)?;
    let elem = comp.field(SynField::Body)?;
    let single = arch_build_slice_expr(matched, elem, start_val, &start_expr, &count_expr)?;
    validate_edits(vec![replace(comp.range(), single)])
}

/// Rewrites an append `for` loop calling `.forecast(..., start=i)` per origin.
fn arch_rewrite_for(
    matched: PyNode<'_>,
    for_stmt: PyNode<'_>,
    start_val: PyNode<'_>,
    loop_var: &str,
) -> Option<Vec<Edit>> {
    if for_stmt.field(SynField::Left)?.text() != loop_var {
        return None;
    }
    let (start_expr, count_expr) = parse_step1_range(for_stmt.field(SynField::Right)?)?;
    let stmts = block_stmts(for_stmt.field(SynField::Body)?);
    if stmts.len() != 1 || stmts[0].kind() != SynKind::ExpressionStatement {
        return None;
    }
    let append_call = stmts[0].named_children().next()?;
    let (acc_name, elem) = parse_append_call(append_call)?;
    let single = arch_build_slice_expr(matched, elem, start_val, &start_expr, &count_expr)?;
    let mut edits = Vec::new();
    let replacement = if let Some(prev) = prev_stmt(for_stmt)
        && is_empty_list_init(prev, acc_name)
    {
        edits.push(delete(full_stmt_removal_range(prev)?));
        format!("{acc_name} = {single}")
    } else {
        format!("{acc_name}.extend({single})")
    };
    edits.push(replace(for_stmt.range(), replacement));
    validate_edits(edits)
}

/// Converts a per-origin `forecast(..., start=i)...` expression into a single sliced call.
fn arch_build_slice_expr(
    matched: PyNode<'_>,
    elem: PyNode<'_>,
    start_val: PyNode<'_>,
    start_expr: &str,
    count_expr: &str,
) -> Option<String> {
    if elem.range().start != matched.range().start || elem.range().end < matched.range().end {
        return None;
    }
    let source = matched.source();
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

#[cfg(test)]
mod tests {
    use super::*;
    use xpd_fix::edit::splice;
    use xpd_python::SyntaxView;

    fn apply(
        source: &str,
        kind: SynKind,
        fixer: impl Fn(PyNode<'_>) -> Option<Vec<Edit>>,
    ) -> Option<String> {
        let view = SyntaxView::parse(source);
        let node = view.root(source).dfs().find(|n| n.kind() == kind)?;
        let edits = fixer(node)?;
        Some(splice(source, &edits))
    }

    #[test]
    fn statsmodels_ols_rewrites_direct_and_from_formula() {
        assert_eq!(
            apply(
                "sm.OLS(y, X, weights=w)\n",
                SynKind::Call,
                statsmodels_ols_to_wls
            )
            .as_deref(),
            Some("sm.WLS(y, X, weights=w)\n")
        );
        assert_eq!(
            apply(
                "smf.ols.from_formula('y ~ x', data=df)\n",
                SynKind::Call,
                statsmodels_ols_to_wls
            )
            .as_deref(),
            Some("smf.wls.from_formula('y ~ x', data=df)\n")
        );
    }

    #[test]
    fn quantile_percent_shifts_exact_decimals() {
        assert_eq!(
            apply(
                "qrf.predict(X, quantiles=[5, 50, 95])\n",
                SynKind::Call,
                quantile_percent_to_fraction
            )
            .as_deref(),
            Some("qrf.predict(X, quantiles=[0.05, 0.5, 0.95])\n")
        );
        assert_eq!(
            apply(
                "qrf.predict(X, quantiles=[0.5, 50])\n",
                SynKind::Call,
                quantile_percent_to_fraction
            ),
            None
        );
    }
}
