//! Runtime measurement analyzer for Matplotlib and Seaborn figure payloads.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use super::super::color;
use super::super::{Finding, Kind, is_all_caps, looks_like_identifier};
use super::plotly_chart::median_banking_angle;
use super::{
    BASIS_RE, ERROR_BASIS_RE, FigureCtx, MONEY_RE, SMALL_DATA, format_cvd_modes,
    is_alpha_with_unsorted_values, year_of,
};

pub(super) fn analyze_matplotlib(
    ctx: &FigureCtx<'_>,
    raw: &Value,
    findings: &mut Vec<Finding>,
) -> Value {
    let marks = raw
        .get("marks")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let total_values = check_mpl_marks_and_canvas(ctx, raw, &marks, findings);
    let any_span = check_mpl_colors_and_axes(ctx, raw, &marks, findings);
    check_mpl_texts(ctx, raw, any_span, findings);

    let mut summary = BTreeMap::new();
    summary.insert("canvas", raw.get("canvas").cloned().unwrap_or(Value::Null));
    summary.insert("values", json!({"total": total_values, "marks": marks}));
    summary.insert("text", raw.get("texts").cloned().unwrap_or(Value::Null));
    json!(summary)
}

fn check_mpl_marks_and_canvas(
    ctx: &FigureCtx<'_>,
    raw: &Value,
    marks: &[Value],
    findings: &mut Vec<Finding>,
) -> usize {
    let width = raw.pointer("/canvas/width").and_then(Value::as_f64);
    let height = raw.pointer("/canvas/height").and_then(Value::as_f64);
    let panels = raw
        .pointer("/canvas/panels")
        .and_then(Value::as_u64)
        .unwrap_or(1);
    if let (Some(w), Some(h)) = (width, height)
        && panels == 1
        && h > w
    {
        ctx.push(
            findings,
            Kind::VerticalAspectRatio,
            "mpl-vertical",
            &format!("Single-panel canvas {w:.0} by {h:.0} px is taller than wide."),
            2,
        );
    }
    let total_values: usize = marks
        .iter()
        .filter_map(|m| m.get("values").and_then(Value::as_u64))
        .filter_map(|v| usize::try_from(v).ok())
        .sum();
    if total_values > 0 && total_values <= SMALL_DATA {
        ctx.push(
            findings,
            Kind::SmallDataChart,
            "mpl-small-data",
            &format!(
                "Figure draws only {total_values} values ({SMALL_DATA} or fewer), which a table or sentence shows better."
            ),
            2,
        );
    }
    let pie_slices: usize = marks
        .iter()
        .filter(|m| m.get("mark").and_then(Value::as_str) == Some("pie"))
        .filter_map(|m| m.get("values").and_then(Value::as_u64))
        .filter_map(|v| usize::try_from(v).ok())
        .sum();
    if pie_slices > 0 {
        ctx.push(
            findings,
            Kind::PieChart,
            "mpl-pie",
            &format!("Pie draws {pie_slices} slices."),
            3,
        );
    }
    total_values
}

fn check_mpl_cvd_pairs(ctx: &FigureCtx<'_>, raw: &Value, findings: &mut Vec<Finding>) {
    let styles = raw
        .get("styles")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let annotations_nonempty = raw
        .pointer("/texts/annotations")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty());
    let mut discrete_colors: BTreeSet<String> = BTreeSet::new();
    for style in &styles {
        let name = style
            .get("trace")
            .and_then(Value::as_str)
            .unwrap_or("trace");
        if let Some(lw) = style.get("width").and_then(Value::as_f64)
            && lw >= 4.0
        {
            ctx.push(
                findings,
                Kind::ThickLine,
                &format!("mpl-thick-{name}"),
                &format!("Line `{name}` has width {lw:.1} pt. Keep data lines thin and delicate."),
                1,
            );
        }
        if let Some(c) = style.get("color").and_then(Value::as_str) {
            discrete_colors.insert(c.trim().to_ascii_lowercase());
        }
    }
    if discrete_colors.len() > 8 {
        ctx.push(
            findings,
            Kind::TooManyColors,
            "mpl-too-many-colors",
            &format!(
                "Figure encodes {} distinct colors; keep categorical palettes to 8 or fewer.",
                discrete_colors.len()
            ),
            2,
        );
    }
    if raw.get("legend").and_then(Value::as_bool) == Some(true)
        && !annotations_nonempty
        && (2..=6).contains(&styles.len())
    {
        ctx.push(
            findings,
            Kind::LegendInsteadOfLabels,
            "mpl-legend-instead-of-labels",
            &format!(
                "Matplotlib figure relies on a legend for {} series without direct labels. Label series directly on the axes and remove the legend.",
                styles.len()
            ),
            2,
        );
    }
    if annotations_nonempty {
        return;
    }
    for (idx, first) in styles.iter().enumerate() {
        let Some(c1) = first
            .get("color")
            .and_then(Value::as_str)
            .and_then(color::parse_color)
        else {
            continue;
        };
        for second in &styles[idx + 1..] {
            if first.get("dash") != second.get("dash")
                || first.get("markers") != second.get("markers")
            {
                continue;
            }
            let Some(c2) = second
                .get("color")
                .and_then(Value::as_str)
                .and_then(color::parse_color)
            else {
                continue;
            };
            let modes = color::cvd_collisions(c1, c2);
            if !modes.is_empty() {
                let a = first.get("trace").and_then(Value::as_str).unwrap_or("a");
                let b = second.get("trace").and_then(Value::as_str).unwrap_or("b");
                ctx.push(
                    findings,
                    Kind::CvdCollision,
                    &format!("mpl-cvd-{a}-{b}"),
                    &format!(
                        "`{a}` and `{b}` collapse under {} with no direct labels.",
                        format_cvd_modes(&modes)
                    ),
                    3,
                );
            }
        }
    }
}

fn check_mpl_colors_and_axes(
    ctx: &FigureCtx<'_>,
    raw: &Value,
    marks: &[Value],
    findings: &mut Vec<Finding>,
) -> Option<i32> {
    check_mpl_cvd_pairs(ctx, raw, findings);
    if raw.get("has_box_spines").and_then(Value::as_bool) == Some(true) {
        ctx.push(
            findings,
            Kind::BoxedFrame,
            "mpl-box-spines",
            "Matplotlib axes keep all four box spines visible. Hide top and right spines (`ax.spines[['top', 'right']].set_visible(False)`).",
            1,
        );
    }
    if raw.get("has_grid").and_then(Value::as_bool) == Some(true) {
        ctx.push(
            findings,
            Kind::HeavyGrid,
            "mpl-two-way-grid",
            "Matplotlib axes enable gridlines on both x and y axes. Suppress the grid or keep only faint gridlines perpendicular to the value axis.",
            2,
        );
    }
    if raw.get("has_log_bars").and_then(Value::as_bool) == Some(true) {
        ctx.push(
            findings,
            Kind::LogScaleBars,
            "mpl-log-bars",
            "Matplotlib draws bars on a logarithmic axis, distorting bar lengths. Use dots or points on log scales.",
            3,
        );
    }
    if raw.get("has_twin").and_then(Value::as_bool) == Some(true) {
        ctx.push(
            findings,
            Kind::DualAxis,
            "mpl-twin",
            "Figure overlays twin axes on the same panel.",
            3,
        );
    }
    let has_bar = marks
        .iter()
        .any(|m| matches!(m.get("mark").and_then(Value::as_str), Some("bar" | "area")));
    if has_bar
        && let Some(ranges) = raw.get("y_ranges").and_then(Value::as_array)
        && ranges.iter().any(|r| {
            r.as_array()
                .is_some_and(|pair| pair.len() == 2 && pair[0].as_f64().is_some_and(|lo| lo > 0.0))
        })
    {
        ctx.push(
            findings,
            Kind::NonZeroBaseline,
            "mpl-nonzero",
            "Bar or area y-axis starts above zero.",
            3,
        );
    }
    check_mpl_xs_series(ctx, raw, marks, findings)
}

fn check_mpl_xs_series(
    ctx: &FigureCtx<'_>,
    raw: &Value,
    marks: &[Value],
    findings: &mut Vec<Finding>,
) -> Option<i32> {
    let canvas_w = raw.pointer("/canvas/width").and_then(Value::as_f64);
    let canvas_h = raw.pointer("/canvas/height").and_then(Value::as_f64);
    let mark_by_trace: BTreeMap<&str, &str> = marks
        .iter()
        .filter_map(|m| Some((m.get("trace")?.as_str()?, m.get("mark")?.as_str()?)))
        .collect();
    let mut any_span: Option<i32> = None;
    if let Some(xs_list) = raw.get("xs").and_then(Value::as_array) {
        for trace in xs_list {
            let tname = trace
                .get("trace")
                .and_then(Value::as_str)
                .unwrap_or("trace");
            let mark = mark_by_trace.get(tname).copied().unwrap_or("");
            if let Some(xs) = trace.get("x").and_then(Value::as_array) {
                let years: BTreeSet<i32> = xs.iter().filter_map(year_of).collect();
                if xs.len() == 2 {
                    ctx.push(
                        findings,
                        Kind::MissingContext,
                        &format!("mpl-two-points-{tname}"),
                        &format!("`{tname}` has only two x values with no baseline context."),
                        2,
                    );
                } else if years.len() > 2
                    && let (Some(first), Some(last)) = (years.first(), years.last())
                {
                    let span = last - first + 1;
                    any_span = Some(any_span.map_or(span, |p| p.max(span)));
                }
                if mark == "bar"
                    && let Some(ys) = trace.get("y").and_then(Value::as_array)
                {
                    let labels: Vec<String> = xs
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect();
                    let nums: Vec<f64> = ys.iter().filter_map(Value::as_f64).collect();
                    if is_alpha_with_unsorted_values(&labels, &nums) {
                        ctx.push(
                            findings,
                            Kind::AlphabeticalOrder,
                            &format!("mpl-alpha-{tname}"),
                            &format!(
                                "Bars in `{tname}` are ordered alphabetically while values are unsorted."
                            ),
                            2,
                        );
                    }
                }
                if mark == "lines"
                    && let (Some(w), Some(h)) = (canvas_w, canvas_h)
                    && let Some(ys) = trace.get("y").and_then(Value::as_array)
                    && let Some(angle) = median_banking_angle(xs, ys, w, h, (None, None))
                    && !(15.0..=75.0).contains(&angle)
                {
                    ctx.push(
                        findings,
                        Kind::PoorBanking,
                        &format!("mpl-banking-{tname}"),
                        &format!(
                            "Line `{tname}` has median absolute slope angle {angle:.0} degrees (bank near 45 degrees)."
                        ),
                        1,
                    );
                }
            }
        }
    }
    any_span
}

fn check_mpl_texts(
    ctx: &FigureCtx<'_>,
    raw: &Value,
    any_span: Option<i32>,
    findings: &mut Vec<Finding>,
) {
    let title = raw
        .pointer("/texts/title")
        .and_then(Value::as_str)
        .unwrap_or("");
    if !title.is_empty() && is_all_caps(title) {
        ctx.push(
            findings,
            Kind::AllCapsText,
            "mpl-caps",
            &format!("Title `{title}` is written in all capitals."),
            2,
        );
    }
    if let Some(angles) = raw.pointer("/texts/tick_angles").and_then(Value::as_array)
        && let Some(angle) = angles
            .iter()
            .filter_map(Value::as_f64)
            .find(|a| a.abs() > 0.0 && (a.abs() % 180.0) > 0.0)
    {
        ctx.push(
            findings,
            Kind::RotatedTicks,
            "mpl-rotated",
            &format!("Tick labels are rotated by {angle:.0} degrees."),
            2,
        );
    }
    let axis_titles: Vec<&str> = raw
        .pointer("/texts/axis_titles")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    check_mpl_axis_labels(ctx, raw, title, &axis_titles, findings);
    let annotations: Vec<&str> = raw
        .pointer("/texts/annotations")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let words = format!(
        "{title} {} {}",
        axis_titles.join(" "),
        annotations.join(" ")
    );
    if raw.get("has_bar_errorbars").and_then(Value::as_bool) == Some(true) {
        ctx.push(
            findings,
            Kind::DynamitePlot,
            "mpl-dynamite",
            "Matplotlib bar container attaches error bars, hiding distribution skew and outliers.",
            2,
        );
    }
    if raw.get("has_errorbars").and_then(Value::as_bool) == Some(true)
        && !ERROR_BASIS_RE.is_match(&words)
    {
        ctx.push(
            findings,
            Kind::UnlabeledErrorBars,
            "mpl-unlabeled-err",
            "Matplotlib figure draws error bars without stating whether they show SD, SE, confidence, or credible intervals.",
            3,
        );
    }
    if let Some(matched) = MONEY_RE.find(&words)
        && !BASIS_RE.is_match(&words)
    {
        let span_note = any_span
            .map(|span| format!(" over {span} years"))
            .unwrap_or_default();
        ctx.push(
            findings,
            Kind::UndeflatedMoney,
            "mpl-money",
            &format!(
                "Figure shows money (`{}`){span_note} without nominal, real, or constant basis.",
                matched.as_str()
            ),
            2,
        );
    }
}

fn check_mpl_axis_labels(
    ctx: &FigureCtx<'_>,
    raw: &Value,
    title: &str,
    axis_titles: &[&str],
    findings: &mut Vec<Finding>,
) {
    for axis_title in axis_titles {
        if looks_like_identifier(axis_title) {
            ctx.push(
                findings,
                Kind::ColumnNameLabel,
                &format!("mpl-col-label-{axis_title}"),
                &format!(
                    "Axis label `{axis_title}` looks like a raw column identifier. Spell out axis labels in plain words with units."
                ),
                2,
            );
        }
    }
    let has_non_pie_marks = raw
        .get("marks")
        .and_then(Value::as_array)
        .is_some_and(|arr| {
            arr.iter()
                .any(|m| m.get("mark").and_then(Value::as_str) != Some("pie"))
        });
    if has_non_pie_marks && axis_titles.is_empty() {
        let message = if title.is_empty() {
            "Matplotlib figure has no title and no axis labels. Add a clear title and label axes with spelled-out names and units."
        } else {
            "Matplotlib figure has no axis labels. Label axes with spelled-out names and units."
        };
        ctx.push(
            findings,
            Kind::MissingLabels,
            "mpl-missing-labels",
            message,
            2,
        );
    }
}
