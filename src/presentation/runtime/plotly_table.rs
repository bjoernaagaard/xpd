//! Runtime measurement analyzer for Plotly `go.Table` specs.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::super::{Finding, Kind, is_all_caps, looks_like_identifier};
use super::{
    FigureCtx, UNGROUPED_TABLE_ROWS, decimal_digits, is_alpha_with_unsorted_values,
    mixes_zero_and_missing, plain_text,
};

pub(super) fn analyze_plotly_table(
    ctx: &FigureCtx<'_>,
    trace: &Value,
    layout: &Value,
    findings: &mut Vec<Finding>,
) -> Value {
    let headers: Vec<String> = trace
        .pointer("/header/values")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().map(|v| plain_text(Some(v))).collect())
        .unwrap_or_default();
    let columns: Vec<Vec<&Value>> = trace
        .pointer("/cells/values")
        .and_then(Value::as_array)
        .map(|cols| {
            cols.iter()
                .map(|col| col.as_array().map_or_else(Vec::new, |a| a.iter().collect()))
                .collect()
        })
        .unwrap_or_default();
    let row_count = columns.first().map_or(0, Vec::len);

    check_plotly_table_chrome(ctx, trace, &headers, row_count, findings);
    check_plotly_table_columns(ctx, trace, &headers, &columns, row_count, findings);

    let title = plain_text(
        layout
            .pointer("/title/text")
            .or_else(|| layout.get("title")),
    );
    if !title.is_empty() && is_all_caps(&title) {
        ctx.push(
            findings,
            Kind::AllCapsText,
            "table-caps-title",
            &format!("Table title `{title}` is written in all capitals."),
            2,
        );
    }

    json!({
        "table-structure": {"rows": row_count, "columns": headers.len(), "headers": headers},
        "text": {"title": title},
    })
}

fn check_plotly_table_chrome(
    ctx: &FigureCtx<'_>,
    trace: &Value,
    headers: &[String],
    row_count: usize,
    findings: &mut Vec<Finding>,
) {
    for header in headers {
        if is_all_caps(header) || looks_like_identifier(header) {
            ctx.push(
                findings,
                Kind::TableRawHeader,
                &format!("table-header-{header}"),
                &format!("Table header `{header}` is a raw identifier or all-caps label."),
                2,
            );
        }
    }
    if let Some(fill) = trace.pointer("/cells/fill/color").and_then(Value::as_array) {
        let palette: BTreeSet<String> = fill
            .iter()
            .flat_map(|item| {
                item.as_array().map_or_else(
                    || {
                        item.as_str()
                            .map(|s| vec![s.to_owned()])
                            .unwrap_or_default()
                    },
                    |inner| {
                        inner
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect::<Vec<_>>()
                    },
                )
            })
            .collect();
        if palette.len() >= 2 {
            ctx.push(
                findings,
                Kind::TableZebraStriping,
                "table-zebra",
                "Table applies multiple alternating cell fill colors. Remove zebra striping.",
                2,
            );
        }
    }
    if let Some(width) = trace.pointer("/cells/line/width").and_then(Value::as_f64)
        && width >= 2.0
    {
        ctx.push(
            findings,
            Kind::TableVerticalRules,
            "table-borders",
            &format!("Table draws heavy cell borders (`line.width={width}`)."),
            2,
        );
    }
    if trace.pointer("/header/fill").is_none() && trace.pointer("/cells/fill").is_none() {
        ctx.push(
            findings,
            Kind::TableVerticalRules,
            "table-default-chrome",
            "Table uses default Plotly gray cell fills and white gridlines. Set flat `header.fill`, `cells.fill`, and `cells.line.width=0`.",
            2,
        );
    }
    if row_count > UNGROUPED_TABLE_ROWS {
        ctx.push(
            findings,
            Kind::TableUngroupedRows,
            "table-ungrouped",
            &format!(
                "Table has {row_count} flat rows with no topical grouping. Group into clusters of 3 to 7 rows."
            ),
            2,
        );
    }
}

fn align_at(aligns: Option<&Value>, idx: usize) -> Option<&str> {
    aligns.and_then(|a| {
        a.as_str().or_else(|| {
            a.as_array()
                .and_then(|arr| arr.get(idx))
                .and_then(Value::as_str)
        })
    })
}

fn check_plotly_table_columns(
    ctx: &FigureCtx<'_>,
    trace: &Value,
    headers: &[String],
    columns: &[Vec<&Value>],
    row_count: usize,
    findings: &mut Vec<Finding>,
) {
    let aligns = trace.pointer("/cells/align");
    let header_aligns = trace.pointer("/header/align");
    let has_format = trace.pointer("/cells/format").is_some_and(|v| !v.is_null());
    let mut first_text_col: Option<Vec<String>> = None;
    let mut first_num_col: Option<Vec<f64>> = None;

    for (idx, col) in columns.iter().enumerate() {
        let label = headers
            .get(idx)
            .filter(|s| !s.is_empty())
            .cloned()
            .unwrap_or_else(|| format!("column {idx}"));
        let nums: Vec<f64> = col.iter().filter_map(|v| v.as_f64()).collect();
        let non_null = col.iter().filter(|v| !v.is_null()).count();
        let is_numeric = non_null > 0 && nums.len() * 2 >= non_null;
        let col_align = align_at(aligns, idx);
        let hdr_align = align_at(header_aligns, idx);

        if is_numeric {
            if first_num_col.is_none() && nums.len() == row_count {
                first_num_col = Some(nums.clone());
            }
            if !has_format {
                check_numeric_precision(ctx, "table-unfmt", &label, &nums, findings);
            }
            if col_align != Some("right") {
                ctx.push(
                    findings,
                    Kind::TableNumberAlignment,
                    &format!("table-align-{label}"),
                    &format!(
                        "Numeric column `{label}` is not right-aligned. Set `cells.align='right'`."
                    ),
                    2,
                );
            }
            if hdr_align != Some("right") {
                ctx.push(
                    findings,
                    Kind::TableNumberAlignment,
                    &format!("table-header-align-{label}"),
                    &format!(
                        "Numeric column header `{label}` is not right-aligned to match its cells. Set `header.align` to match `cells.align`."
                    ),
                    2,
                );
            }
            if mixes_zero_and_missing(col) {
                ctx.push(
                    findings,
                    Kind::TableMissingZeroAmbiguity,
                    &format!("table-missing-zero-{label}"),
                    &format!(
                        "Column `{label}` mixes exact zeros and missing values without explicit missing notation."
                    ),
                    2,
                );
            }
        } else {
            if let Some(cell_align) = col_align
                && hdr_align != Some(cell_align)
            {
                ctx.push(
                    findings,
                    Kind::TableNumberAlignment,
                    &format!("table-header-align-{label}"),
                    &format!(
                        "Table header `{label}` alignment does not match its column cells. Set `header.align` to match `cells.align`."
                    ),
                    2,
                );
            }
            if first_text_col.is_none() {
                let texts: Vec<String> = col
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect();
                if texts.len() == row_count {
                    first_text_col = Some(texts);
                }
            }
        }
    }
    if let (Some(labels), Some(nums)) = (first_text_col, first_num_col)
        && is_alpha_with_unsorted_values(&labels, &nums)
    {
        ctx.push(
            findings,
            Kind::TableAlphabeticalOrder,
            "table-alpha-order",
            "Table rows are ordered alphabetically while numeric values are unsorted. Order rows by content or value.",
            2,
        );
    }
}

pub(super) fn check_numeric_precision(
    ctx: &FigureCtx<'_>,
    prefix: &str,
    label: &str,
    nums: &[f64],
    findings: &mut Vec<Finding>,
) {
    let decimals: BTreeSet<usize> = nums.iter().map(|v| decimal_digits(*v)).collect();
    let max_dec = decimals.iter().copied().max().unwrap_or(0);
    if max_dec > 4 || (decimals.len() >= 3 && max_dec >= 2) {
        ctx.push(
            findings,
            Kind::TableUnformattedNumbers,
            &format!("{prefix}-{label}"),
            &format!(
                "Numeric column `{label}` shows unformatted or inconsistent decimals (up to {max_dec} places)."
            ),
            2,
        );
    }
}
