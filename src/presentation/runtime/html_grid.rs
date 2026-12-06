//! Runtime measurement analyzers for HTML tables (`great_tables`, `pandas.Styler`) and AG Grid specs.

use serde_json::{Value, json};

use super::super::{Finding, Kind, html_table, is_all_caps, looks_like_identifier};
use super::plotly_table::check_numeric_precision;
use super::{
    FigureCtx, UNGROUPED_TABLE_ROWS, is_alpha_with_unsorted_values, mixes_zero_and_missing,
};

pub(super) fn analyze_html_table(
    ctx: &FigureCtx<'_>,
    spec: &Value,
    findings: &mut Vec<Finding>,
) -> Value {
    let html = spec.get("html").and_then(Value::as_str).unwrap_or_default();
    let Some(report) = html_table::measure_html_table(html) else {
        return json!({"table-structure": {"rows": 0, "columns": 0, "headers": []}});
    };
    for defect in report.defects {
        ctx.push(findings, defect.kind, &defect.key, &defect.evidence, 2);
    }
    report.facts
}

/// Analyzes an AG Grid `{ columnDefs, rowData, defaultColDef, dashGridOptions/gridOptions }` spec.
pub(super) fn analyze_ag_grid(
    ctx: &FigureCtx<'_>,
    spec: &Value,
    findings: &mut Vec<Finding>,
) -> Value {
    let col_defs: Vec<&Value> = spec
        .get("columnDefs")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().collect())
        .unwrap_or_default();
    let rows: Vec<&Value> = spec
        .get("rowData")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().collect())
        .unwrap_or_default();
    let default_col = spec.get("defaultColDef").unwrap_or(&Value::Null);
    let grid_opts = spec
        .get("dashGridOptions")
        .or_else(|| spec.get("gridOptions"))
        .unwrap_or(&Value::Null);

    let has_row_group = check_ag_grid_chrome(ctx, spec, grid_opts, &col_defs, rows.len(), findings);
    let headers = check_ag_grid_columns(ctx, &col_defs, default_col, &rows, findings);

    json!({
        "table-structure": {
            "rows": rows.len(),
            "columns": col_defs.len(),
            "grouped": has_row_group,
            "headers": headers,
        }
    })
}

fn check_ag_grid_chrome(
    ctx: &FigureCtx<'_>,
    spec: &Value,
    grid_opts: &Value,
    col_defs: &[&Value],
    row_count: usize,
    findings: &mut Vec<Finding>,
) -> bool {
    let has_row_group = col_defs
        .iter()
        .any(|c| c.get("rowGroup").and_then(Value::as_bool) == Some(true));
    if row_count > UNGROUPED_TABLE_ROWS && !has_row_group {
        ctx.push(
            findings,
            Kind::TableUngroupedRows,
            "ag-ungrouped",
            &format!(
                "AG Grid displays {row_count} rows without topical `rowGroup` sections. Group dense tables into clusters of 3 to 7 rows."
            ),
            2,
        );
    }
    if grid_opts.get("columnBorder").and_then(Value::as_bool) == Some(true)
        || spec.pointer("/theme/columnBorder").and_then(Value::as_bool) == Some(true)
    {
        ctx.push(
            findings,
            Kind::TableVerticalRules,
            "ag-column-border",
            "AG Grid enables vertical `columnBorder` lines. Remove vertical gridlines.",
            2,
        );
    }
    let has_zebra = grid_opts
        .get("oddRowBackgroundColor")
        .and_then(Value::as_str)
        .is_some_and(|c| !c.is_empty() && c != "transparent")
        || spec
            .pointer("/theme/oddRowBackgroundColor")
            .and_then(Value::as_str)
            .is_some_and(|c| !c.is_empty() && c != "transparent");
    if has_zebra {
        ctx.push(
            findings,
            Kind::TableZebraStriping,
            "ag-zebra",
            "AG Grid sets `oddRowBackgroundColor` zebra striping. Use plain backgrounds with horizontal topical dividers.",
            2,
        );
    }
    has_row_group
}

fn check_ag_grid_columns(
    ctx: &FigureCtx<'_>,
    col_defs: &[&Value],
    default_col: &Value,
    rows: &[&Value],
    findings: &mut Vec<Finding>,
) -> Vec<String> {
    let mut headers = Vec::new();
    let mut first_text_col: Option<Vec<String>> = None;
    let mut first_num_col: Option<Vec<f64>> = None;

    for col in col_defs {
        let field = col.get("field").and_then(Value::as_str);
        let header = col.get("headerName").and_then(Value::as_str);
        let label = header.or(field).unwrap_or("column").to_owned();
        headers.push(label.clone());

        if let Some(hdr) = header {
            if is_all_caps(hdr) || looks_like_identifier(hdr) {
                ctx.push(
                    findings,
                    Kind::TableRawHeader,
                    &format!("ag-header-{hdr}"),
                    &format!("AG Grid header `{hdr}` is a raw identifier or all-caps label."),
                    2,
                );
            }
        } else if let Some(fld) = field
            && looks_like_identifier(fld)
        {
            ctx.push(
                findings,
                Kind::TableRawHeader,
                &format!("ag-field-{fld}"),
                &format!("AG Grid column `field: '{fld}'` has no spelled-out `headerName`."),
                2,
            );
        }

        let Some(fld) = field else {
            continue;
        };
        let col_values: Vec<&Value> = rows
            .iter()
            .map(|row| row.get(fld).unwrap_or(&Value::Null))
            .collect();
        let nums: Vec<f64> = col_values.iter().filter_map(|v| v.as_f64()).collect();
        let non_null = col_values.iter().filter(|v| !v.is_null()).count();
        let is_numeric = (non_null > 0 && nums.len() * 2 >= non_null)
            || col.get("cellDataType").and_then(Value::as_str) == Some("number");
        let has_formatter = col.get("valueFormatter").is_some_and(|v| !v.is_null())
            || default_col
                .get("valueFormatter")
                .is_some_and(|v| !v.is_null());

        if is_numeric {
            if first_num_col.is_none() && nums.len() == rows.len() {
                first_num_col = Some(nums.clone());
            }
            let right_aligned = col_type_is_right(col)
                || col_type_is_right(default_col)
                || col.pointer("/cellStyle/textAlign").and_then(Value::as_str) == Some("right");
            if !right_aligned {
                ctx.push(
                    findings,
                    Kind::TableNumberAlignment,
                    &format!("ag-align-{label}"),
                    &format!(
                        "AG Grid numeric column `{label}` is not right-aligned. Set `type: 'numericColumn'` or `'rightAligned'`."
                    ),
                    2,
                );
            }
            if !has_formatter {
                check_numeric_precision(ctx, "ag-unfmt", &label, &nums, findings);
                if mixes_zero_and_missing(&col_values) {
                    ctx.push(
                        findings,
                        Kind::TableMissingZeroAmbiguity,
                        &format!("ag-missing-zero-{label}"),
                        &format!(
                            "AG Grid column `{label}` mixes exact zeros and missing values with no `valueFormatter` to distinguish them."
                        ),
                        2,
                    );
                }
            }
        } else if first_text_col.is_none() {
            let texts: Vec<String> = col_values
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
            if texts.len() == rows.len() {
                first_text_col = Some(texts);
            }
        }
    }

    if let (Some(labels), Some(nums)) = (first_text_col, first_num_col)
        && is_alpha_with_unsorted_values(&labels, &nums)
    {
        ctx.push(
            findings,
            Kind::TableAlphabeticalOrder,
            "ag-alpha-order",
            "AG Grid rows are ordered alphabetically while numeric values are unsorted. Sort by content or value.",
            2,
        );
    }
    headers
}

fn col_type_is_right(col: &Value) -> bool {
    match col.get("type") {
        Some(Value::String(s)) => s.contains("numericColumn") || s.contains("rightAligned"),
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(Value::as_str)
            .any(|s| s == "numericColumn" || s == "rightAligned"),
        _ => false,
    }
}
