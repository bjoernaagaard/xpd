//! Runtime adapter execution and unified Rust-native fact analysis for Plotly charts,
//! Plotly `go.Table`, AG Grid specs (Python `dash_ag_grid` and React/TS `ag-grid`), and
//! Matplotlib/Seaborn figures.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::LazyLock;

use anyhow::{Context as _, Result, bail};
use regex::Regex;
use serde_json::{Value, json};

use crate::ledger::adapter_runner::invoke_adapter;
use crate::ledger::{AdapterPolicy, FindingPlace};
use crate::venv;

use super::color::{self, Rgb};
use super::html_table;
use super::inventory::PresentationWorkflow;
use super::{
    Finding, Kind, is_all_caps, is_rainbow_scale, legend_inside_plot, looks_like_identifier,
};

/// The Python extractor embedded in xpd for `.py` adapters.
const FIGURE_FACTS_PY: &str = include_str!("../../py/figure_facts.py");

/// CSS pixels per inch for Plotly canvases.
const CSS_DPI: f64 = 96.0;
/// Maximum number of unlabeled values before a table or sentence communicates faster.
const SMALL_DATA: usize = 4;
/// Maximum rows in a flat table before Tufte recommends topical row groups.
const UNGROUPED_TABLE_ROWS: usize = 12;
/// Minimum rows or bars required to diagnose alphabetical sorting against unsorted values.
const ALPHA_MIN_ITEMS: usize = 4;
/// Minimum line segments required to evaluate 45-degree banking slope.
const BANKING_MIN_SEGMENTS: usize = 6;

static MONEY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(€|\$|£|¥|\beur\b|\beuros?\b|\busd\b|\bdollars?\b|\bdkk\b|\bkroner\b|\bgbp\b|\bprice|\bcost|\brevenue|\bincome|\bwage|\bsalar)")
        .expect("valid money regex")
});

static BASIS_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(nominal|real|constant|deflated|inflation|adjusted|current prices|\d{4} (euro|dollar|prices))")
        .expect("valid basis regex")
});

static HTML_TAG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<[^>]+>").expect("valid html tag regex"));

static YEAR_STR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(\d{4})(-\d{2}(-\d{2})?)?([ T].*)?$").expect("valid year regex")
});

static ERROR_BASIS_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(\b(sd|se|ci|std|sem|iqr|confidence|credible|standard deviation|standard error|margin of error|percentile|quartile)\b|s\.d\.|s\.e\.|\b\d{2}%)",
    )
    .expect("valid error basis regex")
});

static NONNEG_DOMAIN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(age|ages|count|counts|duration|bill|bills|price|prices|income|mass|weight|height|distance|wait|latency|population|revenue)\b",
    )
    .expect("valid nonnegative domain regex")
});

/// Minimum observations per violin trace before smooth density estimates are justified.
const MIN_VIOLIN_POINTS: usize = 15;
/// Plotly's stock colorway used when a trace omits an explicit color and `to_dict()` fallback runs.
const PLOTLY_DEFAULT_COLORWAY: [&str; 10] = [
    "#636efa", "#ef553b", "#00cc96", "#ab63fa", "#ffa15a", "#19d3f3", "#ff6692", "#b6e880",
    "#ff97ff", "#fecb52",
];

/// Outcome of running an adapter and analyzing its figures.
#[derive(Debug)]
pub(crate) struct RuntimeResult {
    pub(crate) summary: Value,
    pub(crate) findings: Vec<Finding>,
}

/// Resolved style metadata for one plotted series.
struct TraceStyle {
    name: String,
    color: Option<String>,
    dash: Option<String>,
    markers: bool,
    /// The marker symbol, a secondary channel that tells series apart without color.
    symbol: Option<String>,
    direct_labels: bool,
    legend_line_end: Option<f64>,
}

/// Context passed into runtime analyzers for one named figure.
struct FigureCtx<'a> {
    name: &'a str,
    adapter: &'a str,
}

impl FigureCtx<'_> {
    fn push(
        &self,
        findings: &mut Vec<Finding>,
        kind: Kind,
        detail_key: &str,
        evidence: &str,
        weight: usize,
    ) {
        findings.push(Finding {
            kind,
            key: format!("runtime\n{}\n{detail_key}", self.name),
            places: vec![FindingPlace::file(self.adapter)],
            evidence: format!("[{}] {evidence}", self.name),
            weight,
        });
    }
}

/// Writes every figure of the Python file `adapter` into `folder` as a self-contained HTML page,
/// and returns the page path of each figure name.
pub(crate) fn write_figure_pages(
    adapter: &str,
    work_dir: &Path,
    folder: &Path,
) -> Result<BTreeMap<String, String>> {
    let output = Command::new(venv::project_python_at(work_dir))
        .arg("-c")
        .arg(FIGURE_FACTS_PY)
        .arg(work_dir.join(adapter))
        .arg(folder)
        .current_dir(work_dir)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("cannot start Python to render `{adapter}`"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "rendering `{adapter}` failed (exit {}): {}",
            output.status,
            stderr.trim()
        );
    }
    let payload: Value = serde_json::from_slice(&output.stdout).with_context(|| {
        format!(
            "rendering `{adapter}` printed no JSON: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )
    })?;
    if let Some(error) = payload.get("error").and_then(Value::as_str) {
        bail!("cannot render `{adapter}`: {error}");
    }
    serde_json::from_value(payload["pages"].clone())
        .with_context(|| format!("rendering `{adapter}` returned no pages"))
}

/// Runs `adapter` in `work_dir` and evaluates every returned figure into facts and findings.
pub(crate) fn measure(
    adapter: &str,
    work_dir: &Path,
    policy: AdapterPolicy,
    workflow: PresentationWorkflow,
) -> Result<RuntimeResult> {
    let payload = match invoke_adapter(adapter, work_dir, FIGURE_FACTS_PY) {
        Ok(payload) => payload,
        Err(error) => {
            if policy == AdapterPolicy::Required {
                return Err(error);
            }
            return Ok(RuntimeResult {
                summary: json!({"adapter": adapter, "figures": [], "error": error.to_string()}),
                findings: Vec::new(),
            });
        }
    };

    if let Some(error) = payload.get("error").and_then(Value::as_str) {
        if policy == AdapterPolicy::Required {
            bail!("adapter `{adapter}` failed: {error}");
        }
        return Ok(RuntimeResult {
            summary: json!({"adapter": adapter, "figures": [], "error": error}),
            findings: Vec::new(),
        });
    }

    let entries = normalize_entries(&payload)?;
    let mut analyzed_figures = Vec::new();
    let mut findings = Vec::new();

    for entry in entries {
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("figure")
            .to_owned();
        let spec = entry.get("spec").unwrap_or(&Value::Null);
        let raw_library = entry
            .get("library")
            .or_else(|| entry.get("kind"))
            .and_then(Value::as_str);
        let library = match raw_library {
            Some("ag-grid" | "ag_grid" | "aggrid") => "ag-grid".to_owned(),
            Some(other) => other.to_owned(),
            None if spec.get("columnDefs").is_some() || spec.get("rowData").is_some() => {
                "ag-grid".to_owned()
            }
            None => "plotly".to_owned(),
        };
        let unresolved = entry
            .get("unresolved")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let ctx = FigureCtx {
            name: &name,
            adapter,
        };

        let mut figure_findings = Vec::new();
        let facts = match library.as_str() {
            "ag-grid" => analyze_ag_grid(&ctx, spec, &mut figure_findings),
            "great-tables" | "pandas-styler" | "html-table" => {
                analyze_html_table(&ctx, spec, &mut figure_findings)
            }
            "matplotlib" => analyze_matplotlib(
                &ctx,
                entry.get("raw").unwrap_or(&Value::Null),
                &mut figure_findings,
            ),
            _ => analyze_plotly(&ctx, spec, &mut figure_findings),
        };
        if runtime_figure_matches_workflow(workflow, library.as_str(), spec) {
            findings.extend(figure_findings);
        }

        analyzed_figures.push(json!({
            "name": name,
            "library": library,
            "unresolved": unresolved,
            "facts": facts,
        }));
    }

    Ok(RuntimeResult {
        summary: json!({
            "adapter": adapter,
            "figures": analyzed_figures,
        }),
        findings,
    })
}

fn runtime_figure_matches_workflow(
    workflow: PresentationWorkflow,
    library: &str,
    spec: &Value,
) -> bool {
    let is_ag_grid = matches!(
        library,
        "ag-grid" | "great-tables" | "pandas-styler" | "html-table"
    );
    let plotly_traces = spec.get("data").and_then(Value::as_array);
    let is_plotly_table_only = plotly_traces.is_some_and(|traces| {
        !traces.is_empty()
            && traces
                .iter()
                .filter(|t| t.get("visible").and_then(Value::as_bool).unwrap_or(true))
                .all(|t| t.get("type").and_then(Value::as_str) == Some("table"))
    });
    let has_plotly_table = plotly_traces.is_some_and(|traces| {
        traces
            .iter()
            .filter(|t| t.get("visible").and_then(Value::as_bool).unwrap_or(true))
            .any(|t| t.get("type").and_then(Value::as_str) == Some("table"))
    });
    match workflow {
        PresentationWorkflow::Tables => is_ag_grid || has_plotly_table,
        PresentationWorkflow::Charts | PresentationWorkflow::Views => {
            !is_ag_grid && !is_plotly_table_only
        }
    }
}

/// Normalizes either `{"figures": [...]}` or `{"figures": {"name": {...}}}` into a sorted list.
fn normalize_entries(payload: &Value) -> Result<Vec<Value>> {
    let Some(figures) = payload.get("figures") else {
        bail!("adapter JSON must hold a `figures` array or object");
    };
    if let Some(array) = figures.as_array() {
        return Ok(array.clone());
    }
    if let Some(map) = figures.as_object() {
        let mut keys: Vec<&String> = map.keys().collect();
        keys.sort();
        let mut out = Vec::with_capacity(keys.len());
        for key in keys {
            let val = &map[key];
            if val.get("spec").is_some() || val.get("raw").is_some() {
                let mut obj = val.clone();
                obj["name"] = json!(key);
                out.push(obj);
            } else if val.get("columnDefs").is_some() || val.get("rowData").is_some() {
                out.push(json!({"name": key, "library": "ag-grid", "spec": val}));
            } else {
                out.push(json!({"name": key, "library": "plotly", "spec": val}));
            }
        }
        return Ok(out);
    }
    bail!("adapter `figures` field must be an array or object")
}

fn plain_text(value: Option<&Value>) -> String {
    let Some(text) = value.and_then(Value::as_str) else {
        return String::new();
    };
    if text.starts_with("Click to enter") {
        return String::new();
    }
    HTML_TAG_RE.replace_all(text, "").trim().to_owned()
}

fn usize_to_f64(value: usize) -> f64 {
    f64::from(u32::try_from(value).unwrap_or(u32::MAX))
}

fn year_of(value: &Value) -> Option<i32> {
    if let Some(num) = value.as_i64()
        && (1800..=2200).contains(&num)
    {
        return i32::try_from(num).ok();
    }
    if let Some(num) = value.as_f64()
        && num.fract() == 0.0
        && (1800.0..=2200.0).contains(&num)
    {
        return format!("{num:.0}").parse::<i32>().ok();
    }
    if let Some(text) = value.as_str()
        && let Some(caps) = YEAR_STR_RE.captures(text.trim())
        && let Ok(year) = caps[1].parse::<i32>()
        && (1800..=2200).contains(&year)
    {
        return Some(year);
    }
    None
}

fn format_cvd_modes(modes: &[color::CvdKind]) -> String {
    modes
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

fn is_alpha_with_unsorted_values(labels: &[String], values: &[f64]) -> bool {
    if labels.len() < ALPHA_MIN_ITEMS || labels.len() != values.len() {
        return false;
    }
    let lowered: Vec<String> = labels.iter().map(|s| s.to_ascii_lowercase()).collect();
    if !lowered.windows(2).all(|w| w[0] <= w[1]) {
        return false;
    }
    let val_asc = values.windows(2).all(|w| w[0] <= w[1]);
    let val_desc = values.windows(2).all(|w| w[0] >= w[1]);
    !val_asc && !val_desc
}

fn mixes_zero_and_missing(values: &[&Value]) -> bool {
    let mut has_zero = false;
    let mut has_missing = false;
    for val in values {
        match val {
            Value::Null => has_missing = true,
            Value::String(s) if s.trim().is_empty() || s.eq_ignore_ascii_case("nan") => {
                has_missing = true;
            }
            Value::Number(n) if n.as_f64().is_some_and(|v| v == 0.0) => has_zero = true,
            _ => {}
        }
    }
    has_zero && has_missing
}

fn decimal_digits(val: f64) -> usize {
    if !val.is_finite() || val.fract() == 0.0 {
        return 0;
    }
    let formatted = format!("{val}");
    formatted
        .split_once('.')
        .map_or(0, |(_, frac)| frac.trim_end_matches('0').len())
}

/// Accumulated facts across all Plotly traces in one figure.
#[derive(Default)]
struct PlotlyAcc {
    panels: BTreeSet<(String, String)>,
    total_values: usize,
    pie_slices: usize,
    marks: Vec<Value>,
    styles: Vec<TraceStyle>,
    x_summaries: Vec<Value>,
    any_years_span: Option<i32>,
    has_bar_or_area: bool,
    has_plot_area: bool,
    has_cartesian: bool,
    legend_series: usize,
    max_trace_points: usize,
    two_point_year_traces: Vec<String>,
    y_bounds: BTreeMap<String, (f64, f64)>,
    discrete_colors: BTreeSet<String>,
    oversaturated_fills: Vec<String>,
}

/// Analyzes a Plotly `{ data, layout }` spec (both charts and `go.Table` traces).
fn analyze_plotly(ctx: &FigureCtx<'_>, spec: &Value, findings: &mut Vec<Finding>) -> Value {
    let layout = spec.get("layout").unwrap_or(&Value::Null);
    let traces: Vec<&Value> = spec
        .get("data")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter(|t| t.get("visible").and_then(Value::as_bool).unwrap_or(true))
                .collect()
        })
        .unwrap_or_default();

    let table_traces: Vec<&Value> = traces
        .iter()
        .copied()
        .filter(|t| t.get("type").and_then(Value::as_str) == Some("table"))
        .collect();
    if !table_traces.is_empty() && table_traces.len() == traces.len() {
        let mut first_facts = Value::Null;
        for (idx, table) in table_traces.iter().enumerate() {
            let facts = if idx == 0 {
                analyze_plotly_table(ctx, table, layout, findings)
            } else {
                let sub_name = format!("{}:table {idx}", ctx.name);
                let sub_ctx = FigureCtx {
                    name: &sub_name,
                    adapter: ctx.adapter,
                };
                analyze_plotly_table(&sub_ctx, table, layout, findings)
            };
            if idx == 0 {
                first_facts = facts;
            }
        }
        return first_facts;
    }

    let canvas = (
        layout.get("width").and_then(Value::as_f64),
        layout.get("height").and_then(Value::as_f64),
    );
    let mut acc = PlotlyAcc::default();
    for (idx, trace) in traces.iter().enumerate() {
        collect_plotly_trace(ctx, idx, trace, layout, canvas, &mut acc, findings);
    }
    if acc.max_trace_points <= 2 {
        for trace_name in &acc.two_point_year_traces {
            ctx.push(
                findings,
                Kind::MissingContext,
                &format!("two-points-{trace_name}"),
                &format!("Trace `{trace_name}` plots only two x values with no baseline context."),
                2,
            );
        }
    }
    if spec
        .get("frames")
        .and_then(Value::as_array)
        .is_some_and(|frames| !frames.is_empty())
    {
        ctx.push(
            findings,
            Kind::AnimationInsteadOfMultiples,
            "animation-frames",
            "Figure animates across frames instead of showing small multiples side by side for direct comparison.",
            2,
        );
    }
    check_plotly_template_and_coloraxis(ctx, layout, &acc, findings);
    check_plotly_canvas_and_colors(ctx, layout, canvas, &acc, findings);
    check_plotly_legend_inside_plot(ctx, layout, &traces, findings);
    let (title, axis_titles, annotations) = check_plotly_layout_axes(ctx, layout, &acc, findings);
    check_plotly_annotations(ctx, layout, &acc, findings);
    check_plotly_distributions_and_uncertainty(
        ctx,
        &traces,
        layout,
        &title,
        &axis_titles,
        &annotations,
        findings,
    );
    check_plotly_scales_and_geospatial(ctx, &traces, layout, findings);
    check_plotly_typography_and_compound(ctx, &traces, layout, canvas, &acc, findings);

    let panel_count = acc.panels.len().max(1);
    let density = match canvas {
        (Some(w), Some(h)) if w > 0.0 && h > 0.0 => {
            let area = (w * h) / (CSS_DPI * CSS_DPI);
            Some(((usize_to_f64(acc.total_values) / area) * 100.0).round() / 100.0)
        }
        _ => None,
    };

    json!({
        "canvas": {"width": canvas.0, "height": canvas.1, "panels": panel_count},
        "values": {"total": acc.total_values, "per_square_inch": density, "marks": acc.marks},
        "x-values": acc.x_summaries,
        "text": {"title": title, "axis_titles": axis_titles, "annotations": annotations},
    })
}

fn record_plotly_trace_metadata(
    idx: usize,
    trace: &Value,
    trace_type: &str,
    trace_name: &str,
    count: usize,
    acc: &mut PlotlyAcc,
) {
    acc.total_values += count;
    if matches!(trace_type, "pie" | "sunburst") {
        acc.pie_slices += count;
    }
    if matches!(trace_type, "bar" | "histogram")
        || trace
            .get("fill")
            .and_then(Value::as_str)
            .is_some_and(|f| f != "none")
    {
        acc.has_bar_or_area = true;
    }
    if !matches!(
        trace_type,
        "pie"
            | "sunburst"
            | "treemap"
            | "icicle"
            | "funnelarea"
            | "parcoords"
            | "parcats"
            | "sankey"
            | "table"
            | "indicator"
    ) {
        acc.has_plot_area = true;
    }
    if matches!(
        trace_type,
        "scatter"
            | "scattergl"
            | "bar"
            | "histogram"
            | "box"
            | "violin"
            | "heatmap"
            | "contour"
            | "area"
            | "candlestick"
            | "ohlc"
            | "waterfall"
            | "funnel"
    ) {
        acc.has_cartesian = true;
    }
    if trace.get("showlegend").and_then(Value::as_bool) != Some(false) {
        acc.legend_series += 1;
    }
    acc.marks
        .push(json!({"trace": trace_name, "mark": trace_type, "values": count}));
    if matches!(
        trace_type,
        "pie" | "sunburst" | "treemap" | "funnelarea" | "indicator"
    ) {
        acc.panels.insert(("domain".to_owned(), format!("{idx}")));
    } else {
        let xa = trace.get("xaxis").and_then(Value::as_str).unwrap_or("x");
        let ya = trace.get("yaxis").and_then(Value::as_str).unwrap_or("y");
        acc.panels.insert((xa.to_owned(), ya.to_owned()));
    }
}

fn collect_plotly_trace(
    ctx: &FigureCtx<'_>,
    idx: usize,
    trace: &Value,
    layout: &Value,
    canvas: (Option<f64>, Option<f64>),
    acc: &mut PlotlyAcc,
    findings: &mut Vec<Finding>,
) {
    let trace_type = trace
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("scatter");
    let trace_name = trace
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map_or_else(|| format!("trace {idx}"), str::to_owned);
    if trace_type == "table" {
        let sub_name = format!("{}:{trace_name}", ctx.name);
        let sub_ctx = FigureCtx {
            name: &sub_name,
            adapter: ctx.adapter,
        };
        analyze_plotly_table(&sub_ctx, trace, layout, findings);
        return;
    }
    let mode = trace.get("mode").and_then(Value::as_str).unwrap_or("");
    let is_line = trace_type == "scatter" && (mode.is_empty() || mode.contains("lines"));
    let count = plotly_trace_count(trace, trace_type);
    record_plotly_trace_metadata(idx, trace, trace_type, &trace_name, count, acc);

    check_plotly_trace_form(ctx, trace, trace_type, &trace_name, mode, findings);
    record_plotly_style(
        ctx,
        idx,
        trace,
        layout,
        trace_type,
        &trace_name,
        mode,
        acc,
        findings,
    );

    if let Some(lw) = trace.pointer("/line/width").and_then(Value::as_f64)
        && lw >= 4.0
    {
        ctx.push(
            findings,
            Kind::ThickLine,
            &format!("thick-line-{trace_name}"),
            &format!("Trace `{trace_name}` has line width {lw} px."),
            1,
        );
    }
    check_plotly_trace_data(
        ctx,
        trace,
        trace_type,
        &trace_name,
        is_line,
        panel_dimensions(trace, layout, canvas),
        resolved_axis_spans(trace, layout),
        acc,
        findings,
    );
}

fn resolved_axis_spans(trace: &Value, layout: &Value) -> (Option<f64>, Option<f64>) {
    let span_of = |key: &str| {
        let range = layout.get(key)?.get("range")?.as_array()?;
        if range.len() != 2 {
            return None;
        }
        let span = (range[1].as_f64()? - range[0].as_f64()?).abs();
        (span.is_finite() && span > 0.0).then_some(span)
    };
    let x_key = axis_layout_key(
        trace.get("xaxis").and_then(Value::as_str).unwrap_or("x"),
        "x",
    );
    let y_key = axis_layout_key(
        trace.get("yaxis").and_then(Value::as_str).unwrap_or("y"),
        "y",
    );
    (span_of(&x_key), span_of(&y_key))
}

fn axis_layout_key(short: &str, prefix: &str) -> String {
    match short.strip_prefix(prefix) {
        Some("") | None => format!("{prefix}axis"),
        Some(suffix) => format!("{prefix}axis{suffix}"),
    }
}

fn domain_span(layout: &Value, key: &str) -> f64 {
    layout
        .get(key)
        .and_then(|axis| axis.get("domain"))
        .and_then(Value::as_array)
        .filter(|d| d.len() == 2)
        .and_then(|d| Some((d[0].as_f64()?, d[1].as_f64()?)))
        .map_or(1.0, |(lo, hi)| (hi - lo).clamp(0.05, 1.0))
}

fn panel_dimensions(
    trace: &Value,
    layout: &Value,
    canvas: (Option<f64>, Option<f64>),
) -> (Option<f64>, Option<f64>) {
    let x_key = axis_layout_key(
        trace.get("xaxis").and_then(Value::as_str).unwrap_or("x"),
        "x",
    );
    let y_key = axis_layout_key(
        trace.get("yaxis").and_then(Value::as_str).unwrap_or("y"),
        "y",
    );
    (
        canvas.0.map(|w| w * domain_span(layout, &x_key)),
        canvas.1.map(|h| h * domain_span(layout, &y_key)),
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal trace data validator sharing accumulated Plotly figure state"
)]
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "private helper invoked once from collect_plotly_trace"
)]
fn check_plotly_trace_data(
    ctx: &FigureCtx<'_>,
    trace: &Value,
    trace_type: &str,
    trace_name: &str,
    is_line: bool,
    canvas: (Option<f64>, Option<f64>),
    axis_spans: (Option<f64>, Option<f64>),
    acc: &mut PlotlyAcc,
    findings: &mut Vec<Finding>,
) {
    if let Some(xs) = trace.get("x").and_then(Value::as_array) {
        acc.max_trace_points = acc.max_trace_points.max(xs.len());
        let years: BTreeSet<i32> = xs.iter().filter_map(year_of).collect();
        if xs.len() == 2 && years.len() == 2 {
            acc.two_point_year_traces.push(trace_name.to_owned());
        }
        if years.len() >= 2
            && let (Some(first), Some(last)) = (years.first(), years.last())
        {
            let span = last - first + 1;
            acc.any_years_span = Some(acc.any_years_span.map_or(span, |prev| prev.max(span)));
        }
        acc.x_summaries
            .push(json!({"trace": trace_name, "count": xs.len()}));
        if trace_type == "bar"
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
                    &format!("alpha-bar-{trace_name}"),
                    &format!(
                        "Bars in `{trace_name}` are ordered alphabetically while values are unsorted."
                    ),
                    2,
                );
            }
        }
    }
    if let Some(ys) = trace.get("y").and_then(Value::as_array) {
        let y_axis = trace
            .get("yaxis")
            .and_then(Value::as_str)
            .unwrap_or("y")
            .to_owned();
        for num in ys
            .iter()
            .filter_map(Value::as_f64)
            .filter(|v| v.is_finite())
        {
            acc.y_bounds
                .entry(y_axis.clone())
                .and_modify(|(lo, hi)| {
                    *lo = lo.min(num);
                    *hi = hi.max(num);
                })
                .or_insert((num, num));
        }
        let refs: Vec<&Value> = ys.iter().collect();
        if mixes_zero_and_missing(&refs) {
            ctx.push(
                findings,
                Kind::ZeroMissingAmbiguity,
                &format!("zero-missing-{trace_name}"),
                &format!("Trace `{trace_name}` mixes exact zeros and missing values."),
                1,
            );
        }
    }
    if is_line
        && let (Some(w), Some(h)) = canvas
        && let (Some(xs), Some(ys)) = (
            trace.get("x").and_then(Value::as_array),
            trace.get("y").and_then(Value::as_array),
        )
        && let Some(angle) = median_banking_angle(xs, ys, w, h, axis_spans)
        && !(15.0..=75.0).contains(&angle)
    {
        ctx.push(
            findings,
            Kind::PoorBanking,
            &format!("banking-{trace_name}"),
            &format!(
                "Line `{trace_name}` has median absolute slope angle {angle:.0} degrees (bank near 45 degrees)."
            ),
            1,
        );
    }
}

fn check_plotly_trace_form(
    ctx: &FigureCtx<'_>,
    trace: &Value,
    trace_type: &str,
    trace_name: &str,
    mode: &str,
    findings: &mut Vec<Finding>,
) {
    if matches!(
        trace_type,
        "scatter3d" | "surface" | "mesh3d" | "bar3d" | "cone" | "streamtube"
    ) {
        ctx.push(
            findings,
            Kind::ExtraDimensions,
            &format!("3d-{trace_name}"),
            &format!(
                "Trace `{trace_name}` uses 3D `{trace_type}` projection. Prefer 2D encodings or small multiples."
            ),
            3,
        );
    }
    if trace_type == "indicator" && mode.contains("gauge") {
        ctx.push(
            findings,
            Kind::DecorativeGauge,
            &format!("gauge-{trace_name}"),
            &format!(
                "Trace `{trace_name}` draws a decorative gauge indicator. Show the number directly or use a bullet chart or sparkline."
            ),
            3,
        );
    }
    if trace_type == "barpolar"
        || (trace.pointer("/marker/sizemode").and_then(Value::as_str) == Some("diameter")
            && trace.pointer("/marker/size").is_some_and(Value::is_array))
    {
        ctx.push(
            findings,
            Kind::DistortedSize,
            &format!("distorted-size-{trace_name}"),
            &format!(
                "Trace `{trace_name}` scales area non-proportionally (`sizemode=\"diameter\"` or polar bar wedges). Use `sizemode=\"area\"` or Cartesian bars."
            ),
            3,
        );
    }
    if trace.pointer("/line/shape").and_then(Value::as_str) == Some("spline") {
        ctx.push(
            findings,
            Kind::SmoothedData,
            &format!("spline-{trace_name}"),
            &format!(
                "Trace `{trace_name}` uses `line.shape=\"spline\"` cosmetic interpolation. Connect points linearly and overlay any statistical smoother as a separate trace."
            ),
            2,
        );
    }
    if trace_type == "heatmap"
        && trace
            .get("zsmooth")
            .and_then(Value::as_str)
            .is_some_and(|s| matches!(s, "best" | "fast"))
    {
        ctx.push(
            findings,
            Kind::SmoothedData,
            &format!("zsmooth-{trace_name}"),
            &format!(
                "Heatmap `{trace_name}` enables `zsmooth`, blurring discrete cells. Remove smoothing to show actual cell values."
            ),
            2,
        );
    }
    if trace
        .pointer("/marker/pattern/shape")
        .and_then(Value::as_str)
        .is_some_and(|shape| !shape.is_empty())
    {
        ctx.push(
            findings,
            Kind::PatternFill,
            &format!("pattern-{trace_name}"),
            &format!(
                "Trace `{trace_name}` uses patterned fill (`marker.pattern`), creating moire vibration. Use flat muted fills or direct labels."
            ),
            2,
        );
    }
}

fn check_plotly_template_and_coloraxis(
    ctx: &FigureCtx<'_>,
    layout: &Value,
    acc: &PlotlyAcc,
    findings: &mut Vec<Finding>,
) {
    if acc.has_plot_area {
        let raw_bg = layout
            .get("plot_bgcolor")
            .or_else(|| layout.pointer("/template/layout/plot_bgcolor"))
            .and_then(Value::as_str);
        let tinted_bg = raw_bg.is_some_and(|bg| {
            let norm: String = bg
                .chars()
                .filter(|c| !c.is_whitespace())
                .map(|c| c.to_ascii_lowercase())
                .collect();
            matches!(
                norm.as_str(),
                "#e5ecf6" | "rgb(229,236,246)" | "rgb(237,237,237)" | "rgb(234,234,242)"
            )
        });
        let stock_template = layout
            .get("template")
            .and_then(Value::as_str)
            .is_some_and(|name| matches!(name, "plotly" | "ggplot2" | "seaborn"));
        let missing_template =
            layout.get("template").is_none() && layout.get("plot_bgcolor").is_none();
        if tinted_bg || stock_template || missing_template {
            ctx.push(
                findings,
                Kind::DefaultTemplate,
                "default-template",
                "Figure uses Plotly's default tinted background or unstyled template. Default to Warm Editorial (`xpd find xpd/recipe/plotly-chart`), or assist the user in picking or tailoring a non-tinted theme (Warm Editorial, Slate Dark, Soft Grid, or Transparent).",
                2,
            );
        }
    }
    if let Some(scale_name) = layout
        .pointer("/coloraxis/colorscale")
        .and_then(Value::as_str)
        && is_rainbow_scale(scale_name)
    {
        ctx.push(
            findings,
            Kind::RainbowColorscale,
            "coloraxis-rainbow",
            &format!(
                "Layout `coloraxis` uses unordered rainbow scale `{scale_name}`. Use a perceptually ordered lightness scale."
            ),
            2,
        );
    }
    if let Some(entries) = layout
        .pointer("/coloraxis/colorscale")
        .and_then(Value::as_array)
    {
        check_colorscale_stops(ctx, entries, "coloraxis", findings);
    }
}

fn default_color_for_trace(layout: &Value, idx: usize) -> String {
    let colorway = layout
        .get("colorway")
        .or_else(|| layout.pointer("/template/layout/colorway"))
        .and_then(Value::as_array);
    if let Some(arr) = colorway {
        let colors: Vec<&str> = arr.iter().filter_map(Value::as_str).collect();
        if !colors.is_empty() {
            return colors[idx % colors.len()].to_owned();
        }
    }
    PLOTLY_DEFAULT_COLORWAY[idx % PLOTLY_DEFAULT_COLORWAY.len()].to_owned()
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal per-trace style collector sharing figure layout and accumulator"
)]
fn record_plotly_style(
    ctx: &FigureCtx<'_>,
    idx: usize,
    trace: &Value,
    layout: &Value,
    trace_type: &str,
    trace_name: &str,
    mode: &str,
    acc: &mut PlotlyAcc,
    findings: &mut Vec<Finding>,
) {
    let is_line = trace_type == "scatter" && (mode.is_empty() || mode.contains("lines"));
    let color_ptr = if is_line {
        "/line/color"
    } else {
        "/marker/color"
    };
    let color = record_plotly_colors(
        ctx, idx, trace, layout, trace_type, trace_name, color_ptr, acc, findings,
    );
    let show_in_legend = trace
        .get("showlegend")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let legend_line_end = (is_line && show_in_legend)
        .then(|| {
            trace
                .get("y")
                .and_then(Value::as_array)
                .and_then(|arr| arr.iter().rev().find_map(Value::as_f64))
        })
        .flatten();
    acc.styles.push(TraceStyle {
        name: trace_name.to_owned(),
        color,
        dash: trace
            .pointer("/line/dash")
            .and_then(Value::as_str)
            .map(str::to_owned),
        markers: mode.contains("markers"),
        symbol: trace
            .pointer("/marker/symbol")
            .and_then(Value::as_str)
            .map(str::to_owned),
        direct_labels: mode.contains("text")
            || trace.get("texttemplate").and_then(Value::as_str).is_some()
            || (trace_type == "bar" && trace.get("text").is_some_and(|v| !v.is_null())),
        legend_line_end,
    });
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal color collector sharing figure layout and accumulator"
)]
fn record_plotly_colors(
    ctx: &FigureCtx<'_>,
    idx: usize,
    trace: &Value,
    layout: &Value,
    trace_type: &str,
    trace_name: &str,
    color_ptr: &str,
    acc: &mut PlotlyAcc,
    findings: &mut Vec<Finding>,
) -> Option<String> {
    let color = trace
        .pointer(color_ptr)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            (matches!(trace_type, "scatter" | "scattergl" | "bar" | "area")
                && trace
                    .pointer("/marker/color")
                    .and_then(Value::as_array)
                    .is_none())
            .then(|| default_color_for_trace(layout, idx))
        });
    if let Some(ref c) = color {
        acc.discrete_colors.insert(c.trim().to_ascii_lowercase());
        let is_filled = matches!(trace_type, "bar" | "histogram")
            || trace
                .get("fill")
                .and_then(Value::as_str)
                .is_some_and(|fill| fill != "none");
        if is_filled && color::parse_color(c).is_some_and(color::is_oversaturated_fill) {
            acc.oversaturated_fills.push(trace_name.to_owned());
        }
    }
    if let Some(arr) = trace.pointer("/marker/color").and_then(Value::as_array) {
        let mut array_oversaturated = false;
        for entry in arr {
            if let Some(c) = entry.as_str() {
                acc.discrete_colors.insert(c.trim().to_ascii_lowercase());
                if matches!(trace_type, "bar" | "histogram")
                    && color::parse_color(c).is_some_and(color::is_oversaturated_fill)
                {
                    array_oversaturated = true;
                }
            }
        }
        if array_oversaturated {
            acc.oversaturated_fills.push(trace_name.to_owned());
        }
    }
    check_custom_colorscale(ctx, trace, trace_name, findings);
    color
}

fn check_custom_colorscale(
    ctx: &FigureCtx<'_>,
    trace: &Value,
    trace_name: &str,
    findings: &mut Vec<Finding>,
) {
    for ptr in ["/colorscale", "/marker/colorscale", "/line/colorscale"] {
        if let Some(name) = trace.pointer(ptr).and_then(Value::as_str)
            && is_rainbow_scale(name)
        {
            ctx.push(
                findings,
                Kind::RainbowColorscale,
                &format!("rainbow-scale-{trace_name}"),
                &format!(
                    "Trace `{trace_name}` uses unordered rainbow colorscale `{name}`. Use a perceptually ordered lightness scale."
                ),
                2,
            );
            return;
        }
    }
    let scale = trace
        .get("colorscale")
        .or_else(|| trace.pointer("/marker/colorscale"))
        .and_then(Value::as_array);
    if let Some(entries) = scale {
        check_colorscale_stops(ctx, entries, trace_name, findings);
    }
}

fn check_colorscale_stops(
    ctx: &FigureCtx<'_>,
    entries: &[Value],
    target_name: &str,
    findings: &mut Vec<Finding>,
) {
    let stops: Vec<Rgb> = entries
        .iter()
        .filter_map(|item| {
            let color_str = item
                .as_array()
                .and_then(|pair| pair.get(1))
                .and_then(Value::as_str)?;
            color::parse_color(color_str)
        })
        .collect();
    if stops.len() >= 3 && !color::is_luminance_monotonic(&stops) {
        ctx.push(
            findings,
            Kind::RainbowColorscale,
            &format!("nonmonotonic-scale-{target_name}"),
            &format!(
                "`{target_name}` uses a nonmonotonic continuous colorscale. Use a perceptually ordered lightness scale."
            ),
            2,
        );
    }
}

fn has_direct_labels(layout: &Value, acc: &PlotlyAcc) -> bool {
    let has_data_annotations = layout
        .get("annotations")
        .and_then(Value::as_array)
        .is_some_and(|arr| {
            arr.iter().any(|a| {
                if plain_text(a.get("text")).is_empty() {
                    return false;
                }
                let xref = a.get("xref").and_then(Value::as_str).unwrap_or("x");
                let yref = a.get("yref").and_then(Value::as_str).unwrap_or("y");
                !(xref == "paper" && yref == "paper")
            })
        });
    has_data_annotations || acc.styles.iter().any(|s| s.direct_labels)
}

fn check_plotly_color_and_legend(
    ctx: &FigureCtx<'_>,
    layout: &Value,
    acc: &PlotlyAcc,
    findings: &mut Vec<Finding>,
) {
    let any_direct = has_direct_labels(layout, acc);
    for (idx, first) in acc.styles.iter().enumerate() {
        let Some(c1) = first.color.as_deref().and_then(color::parse_color) else {
            continue;
        };
        for second in &acc.styles[idx + 1..] {
            let same_shape = first.dash == second.dash
                && first.markers == second.markers
                && first.symbol == second.symbol;
            if !same_shape || any_direct {
                continue;
            }
            let Some(c2) = second.color.as_deref().and_then(color::parse_color) else {
                continue;
            };
            let modes = color::cvd_collisions(c1, c2);
            if !modes.is_empty() {
                ctx.push(
                    findings,
                    Kind::CvdCollision,
                    &format!("cvd-{}-{}", first.name, second.name),
                    &format!(
                        "`{}` and `{}` collapse under {} with no direct labels or secondary style.",
                        first.name,
                        second.name,
                        format_cvd_modes(&modes)
                    ),
                    3,
                );
            }
        }
    }
    if acc.discrete_colors.len() > 8 {
        ctx.push(
            findings,
            Kind::TooManyColors,
            "too-many-colors",
            &format!(
                "Figure encodes {} distinct discrete colors; keep categorical palettes to 8 or fewer and use direct labels or grouping.",
                acc.discrete_colors.len()
            ),
            2,
        );
    }
    for trace_name in &acc.oversaturated_fills {
        ctx.push(
            findings,
            Kind::OversaturatedFill,
            &format!("oversaturated-{trace_name}"),
            &format!(
                "Filled mark `{trace_name}` uses an overly saturated hue. Use muted or Okabe-Ito fills."
            ),
            1,
        );
    }
    let show_legend = layout
        .get("showlegend")
        .and_then(Value::as_bool)
        .unwrap_or(acc.legend_series > 1);
    if show_legend && !any_direct {
        let ys: Vec<f64> = acc
            .styles
            .iter()
            .filter_map(|s| s.legend_line_end)
            .collect();
        if (2..=6).contains(&ys.len()) {
            ctx.push(
                findings,
                Kind::LegendInsteadOfLabels,
                "legend-instead-of-labels",
                &format!(
                    "Figure relies on a legend for {} line series without direct labels. Label lines directly at their ends and set `showlegend=False`.",
                    ys.len()
                ),
                2,
            );
        }
        if ys.len() >= 3 {
            let lo = ys.iter().copied().fold(f64::INFINITY, f64::min);
            let hi = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let span = hi - lo;
            if span > 0.0 {
                let descending = ys.windows(2).all(|w| w[0] + span * 0.02 >= w[1]);
                let ascending = ys.windows(2).all(|w| w[0] <= w[1] + span * 0.02);
                if !descending && !ascending {
                    ctx.push(
                        findings,
                        Kind::LegendOrderMismatch,
                        "legend-visual-order",
                        "Legend entry order disagrees with the top-to-bottom visual order of the curves at the right edge.",
                        2,
                    );
                }
            }
        }
    }
}

fn check_plotly_canvas_and_colors(
    ctx: &FigureCtx<'_>,
    layout: &Value,
    canvas: (Option<f64>, Option<f64>),
    acc: &PlotlyAcc,
    findings: &mut Vec<Finding>,
) {
    let panel_count = acc.panels.len().max(1);
    if let (Some(w), Some(h)) = canvas
        && panel_count == 1
        && h > w
    {
        ctx.push(
            findings,
            Kind::VerticalAspectRatio,
            "vertical-canvas",
            &format!("Single-panel canvas {w:.0} by {h:.0} px is taller than wide."),
            2,
        );
    }
    let any_direct = has_direct_labels(layout, acc);
    if acc.total_values > 0 && acc.total_values <= SMALL_DATA && !any_direct {
        ctx.push(
            findings,
            Kind::SmallDataChart,
            "small-data",
            &format!(
                "Chart draws only {} unlabeled values ({SMALL_DATA} or fewer), which a table or sentence shows better.",
                acc.total_values
            ),
            2,
        );
    }
    if acc.pie_slices > 0 {
        ctx.push(
            findings,
            Kind::PieChart,
            "pie-slices",
            &format!(
                "Pie draws {} slices. Prefer sorted bars or a table.",
                acc.pie_slices
            ),
            3,
        );
    }
    check_plotly_color_and_legend(ctx, layout, acc, findings);
}

fn check_plotly_legend_inside_plot(
    ctx: &FigureCtx<'_>,
    layout: &Value,
    traces: &[&Value],
    findings: &mut Vec<Finding>,
) {
    if layout["showlegend"].as_bool() == Some(false) {
        return;
    }
    let Some(layout_obj) = layout.as_object() else {
        return;
    };
    let layout_showlegend = layout["showlegend"].as_bool();
    for (key, legend) in layout_obj {
        let is_legend_key = key == "legend"
            || key
                .strip_prefix("legend")
                .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|ch| ch.is_ascii_digit()));
        if !is_legend_key
            || legend["visible"].as_bool() == Some(false)
            || legend["xref"].as_str() == Some("container")
            || legend["yref"].as_str() == Some("container")
        {
            continue;
        }
        let eligible: Vec<&Value> = traces
            .iter()
            .copied()
            .filter(|trace| {
                trace["legend"].as_str().unwrap_or("legend") == key
                    && trace["visible"].as_bool() != Some(false)
                    && trace["showlegend"].as_bool() != Some(false)
            })
            .collect();
        let explicit_show = layout_showlegend == Some(true)
            || legend["visible"].as_bool() == Some(true)
            || eligible
                .iter()
                .any(|trace| trace["showlegend"].as_bool() == Some(true));
        let multi_item = eligible
            .iter()
            .any(|trace| matches!(trace["type"].as_str(), Some("pie" | "funnelarea")));
        if !(eligible.len() >= 2 || multi_item || (!eligible.is_empty() && explicit_show)) {
            continue;
        }
        if let (Some(x), Some(y)) = (legend["x"].as_f64(), legend["y"].as_f64())
            && legend_inside_plot(
                (x, y),
                (legend["xanchor"].as_str(), legend["yanchor"].as_str()),
            )
        {
            ctx.push(
                findings,
                Kind::LegendInsidePlot,
                &format!("legend-inside-plot-{key}"),
                &format!("Legend `{key}` is positioned inside the plot at ({x}, {y})."),
                2,
            );
        }
    }
}

fn check_plotly_layout_axes(
    ctx: &FigureCtx<'_>,
    layout: &Value,
    acc: &PlotlyAcc,
    findings: &mut Vec<Finding>,
) -> (String, Vec<String>, Vec<String>) {
    let title = plain_text(
        layout
            .pointer("/title/text")
            .or_else(|| layout.get("title")),
    );
    if !title.is_empty() && is_all_caps(&title) {
        ctx.push(
            findings,
            Kind::AllCapsText,
            "caps-title",
            &format!("Title `{title}` is written in all capitals."),
            2,
        );
    }
    let annotations: Vec<String> = layout
        .get("annotations")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|a| plain_text(a.get("text")))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let mut axis_titles = Vec::new();
    let (x_grid_visible, y_grid_visible, y_ranges_by_title) =
        collect_plotly_layout_axes(ctx, layout, acc, &mut axis_titles, findings);
    if x_grid_visible && y_grid_visible {
        ctx.push(
            findings,
            Kind::HeavyGrid,
            "two-way-grid",
            "Figure enables gridlines on both x and y axes. Suppress the grid or keep only faint gridlines perpendicular to the value axis.",
            2,
        );
    }
    check_plotly_free_facets_and_missing_labels(
        ctx,
        acc,
        &title,
        &axis_titles,
        &annotations,
        &y_ranges_by_title,
        findings,
    );
    let words = format!(
        "{title} {} {}",
        axis_titles.join(" "),
        annotations.join(" ")
    );
    if acc.any_years_span.is_some_and(|span| span >= 2)
        && let Some(matched) = MONEY_RE.find(&words)
        && !BASIS_RE.is_match(&words)
    {
        let span_note = acc
            .any_years_span
            .map(|span| format!(" over {span} years"))
            .unwrap_or_default();
        ctx.push(
            findings,
            Kind::UndeflatedMoney,
            "undeflated-money",
            &format!(
                "Figure shows money (`{}`){span_note} without stating nominal, real, or constant units.",
                matched.as_str()
            ),
            2,
        );
    }
    (title, axis_titles, annotations)
}

type AxisRangesByTitle = BTreeMap<String, Vec<(String, f64, f64)>>;

fn collect_plotly_layout_axes(
    ctx: &FigureCtx<'_>,
    layout: &Value,
    acc: &PlotlyAcc,
    axis_titles: &mut Vec<String>,
    findings: &mut Vec<Finding>,
) -> (bool, bool, AxisRangesByTitle) {
    let mut x_grid_visible = false;
    let mut y_grid_visible = false;
    let mut y_ranges_by_title: AxisRangesByTitle = BTreeMap::new();
    if let Some(layout_map) = layout.as_object() {
        for (key, axis) in layout_map {
            let is_overlay_y = key.starts_with("yaxis")
                && key != "yaxis"
                && axis
                    .get("overlaying")
                    .and_then(Value::as_str)
                    .is_some_and(|ov| ov.starts_with('y'));
            if is_overlay_y {
                ctx.push(
                    findings,
                    Kind::DualAxis,
                    key,
                    &format!("Figure defines an overlaying secondary vertical axis `{key}`."),
                    3,
                );
            }
            if !(key.starts_with("xaxis") || key.starts_with("yaxis")) {
                continue;
            }
            if check_plotly_single_axis(ctx, key, axis, acc, axis_titles, findings) {
                if key.starts_with("xaxis") {
                    x_grid_visible = true;
                } else {
                    y_grid_visible = true;
                }
            }
            if key.starts_with("yaxis")
                && !is_overlay_y
                && axis.get("matches").is_none()
                && let Some(range) = axis.get("range").and_then(Value::as_array)
                && range.len() == 2
                && let (Some(lo), Some(hi)) = (range[0].as_f64(), range[1].as_f64())
                && hi > lo
            {
                let axis_title =
                    plain_text(axis.pointer("/title/text").or_else(|| axis.get("title")));
                y_ranges_by_title
                    .entry(axis_title)
                    .or_default()
                    .push((key.clone(), lo, hi));
            }
        }
    }
    (x_grid_visible, y_grid_visible, y_ranges_by_title)
}

fn subplot_titles_have_distinct_units(annotations: &[String]) -> bool {
    let mut units: BTreeSet<String> = BTreeSet::new();
    for text in annotations {
        if let Some(start) = text.rfind('(')
            && let Some(end) = text[start + 1..].find(')')
        {
            let unit = text[start + 1..start + 1 + end].trim().to_ascii_lowercase();
            if !unit.is_empty() {
                units.insert(unit);
            }
        }
    }
    units.len() >= 2
}

fn check_plotly_free_facets_and_missing_labels(
    ctx: &FigureCtx<'_>,
    acc: &PlotlyAcc,
    title: &str,
    axis_titles: &[String],
    annotations: &[String],
    y_ranges_by_title: &BTreeMap<String, Vec<(String, f64, f64)>>,
    findings: &mut Vec<Finding>,
) {
    if acc.panels.len() >= 2 {
        let distinct_units = subplot_titles_have_distinct_units(annotations);
        for (axis_title, ranges) in y_ranges_by_title {
            if axis_title.is_empty() && distinct_units {
                continue;
            }
            if ranges.len() >= 2 {
                let first_span = ranges[0].2 - ranges[0].1;
                let diverges = ranges[1..].iter().any(|(_, lo, hi)| {
                    let span = hi - lo;
                    let max_span = first_span.max(span);
                    max_span > 0.0
                        && ((lo - ranges[0].1).abs() > max_span * 0.15
                            || (hi - ranges[0].2).abs() > max_span * 0.15)
                });
                if diverges {
                    ctx.push(
                        findings,
                        Kind::FreeFacetScales,
                        "free-facet-y-scales",
                        "Multi-panel figure uses mismatched y-axis ranges across panels without `matches`. Share scales across small multiples for direct comparison.",
                        2,
                    );
                    break;
                }
            }
        }
    }
    if acc.has_cartesian && title.is_empty() && axis_titles.is_empty() && annotations.is_empty() {
        ctx.push(
            findings,
            Kind::MissingLabels,
            "missing-axis-titles",
            "Figure has no title and no axis titles. Add a clear title and label axes with spelled-out names and units.",
            2,
        );
    }
}

fn has_error_bar_field(trace: &Value, key: &str) -> bool {
    trace.get(key).is_some_and(|err| {
        let visible = err.get("visible").and_then(Value::as_bool).unwrap_or(true);
        let populated = err
            .get("array")
            .and_then(Value::as_array)
            .is_some_and(|arr| !arr.is_empty())
            || err.get("value").and_then(Value::as_f64).is_some();
        visible && populated
    })
}

fn check_plotly_distributions_and_uncertainty(
    ctx: &FigureCtx<'_>,
    traces: &[&Value],
    layout: &Value,
    title: &str,
    axis_titles: &[String],
    annotations: &[String],
    findings: &mut Vec<Finding>,
) {
    let subtitle = plain_text(layout.pointer("/title/subtitle/text"));
    let trace_names: Vec<String> = traces
        .iter()
        .filter_map(|t| t.get("name").and_then(Value::as_str))
        .map(str::to_owned)
        .collect();
    let words = format!(
        "{title} {subtitle} {} {} {}",
        axis_titles.join(" "),
        annotations.join(" "),
        trace_names.join(" ")
    );
    check_plotly_error_bars(ctx, traces, &words, findings);
    check_plotly_distributions(ctx, traces, layout, &words, findings);
}

fn check_plotly_error_bars(
    ctx: &FigureCtx<'_>,
    traces: &[&Value],
    words: &str,
    findings: &mut Vec<Finding>,
) {
    for (idx, trace) in traces.iter().enumerate() {
        let trace_type = trace
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("scatter");
        let name = trace
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map_or_else(|| format!("trace {idx}"), str::to_owned);
        let has_err =
            has_error_bar_field(trace, "error_y") || has_error_bar_field(trace, "error_x");
        if !has_err {
            continue;
        }
        if trace_type == "bar" {
            ctx.push(
                findings,
                Kind::DynamitePlot,
                &format!("dynamite-{name}"),
                &format!(
                    "Bar trace `{name}` attaches error bars, hiding distribution skew and outliers. Use point estimates with graded intervals or jittered points."
                ),
                2,
            );
        }
        if !ERROR_BASIS_RE.is_match(words) {
            ctx.push(
                findings,
                Kind::UnlabeledErrorBars,
                &format!("unlabeled-err-{name}"),
                &format!(
                    "Trace `{name}` draws error bars without stating whether they show SD, SE, confidence, or credible intervals."
                ),
                3,
            );
        }
    }
}

fn check_plotly_distributions(
    ctx: &FigureCtx<'_>,
    traces: &[&Value],
    layout: &Value,
    words: &str,
    findings: &mut Vec<Finding>,
) {
    let mut histogram_count = 0usize;
    for (idx, trace) in traces.iter().enumerate() {
        let trace_type = trace
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("scatter");
        let name = trace
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map_or_else(|| format!("trace {idx}"), str::to_owned);
        if trace_type == "histogram" {
            histogram_count += 1;
        }
        if trace_type == "violin" {
            let values = trace
                .get("y")
                .or_else(|| trace.get("x"))
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            if (1..MIN_VIOLIN_POINTS).contains(&values) {
                ctx.push(
                    findings,
                    Kind::SparseViolin,
                    &format!("sparse-violin-{name}"),
                    &format!(
                        "Violin trace `{name}` smooths only {values} observations (fewer than {MIN_VIOLIN_POINTS}); plot individual jittered points instead."
                    ),
                    2,
                );
            }
        }
        if matches!(trace_type, "scatter" | "scattergl")
            && trace
                .get("fill")
                .and_then(Value::as_str)
                .is_some_and(|fill| matches!(fill, "tozeroy" | "toself" | "tonexty"))
            && NONNEG_DOMAIN_RE.is_match(words)
            && let Some(xs) = trace.get("x").and_then(Value::as_array)
            && let Some(min_x) = xs.iter().filter_map(Value::as_f64).reduce(f64::min)
            && min_x < 0.0
        {
            ctx.push(
                findings,
                Kind::KdeBoundaryLeak,
                &format!("kde-leak-{name}"),
                &format!(
                    "Density trace `{name}` extends to {min_x:.2} on a non-negative variable. Bound or reflect the kernel density at zero."
                ),
                3,
            );
        }
    }
    if histogram_count >= 2 {
        let barmode = layout
            .get("barmode")
            .and_then(Value::as_str)
            .unwrap_or("overlay");
        if matches!(barmode, "stack" | "overlay") {
            ctx.push(
                findings,
                Kind::StackedOrOverlappingHistogram,
                "multi-histogram",
                &format!(
                    "Figure draws {histogram_count} histograms with `barmode=\"{barmode}\"`. Use overlapping density curves, a mirrored pyramid, or small multiples."
                ),
                2,
            );
        }
    }
}

fn check_plotly_scales_and_geospatial(
    ctx: &FigureCtx<'_>,
    traces: &[&Value],
    layout: &Value,
    findings: &mut Vec<Finding>,
) {
    for (idx, trace) in traces.iter().enumerate() {
        let trace_type = trace
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("scatter");
        let name = trace
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map_or_else(|| format!("trace {idx}"), str::to_owned);
        if trace_type == "bar" {
            let orient = trace
                .get("orientation")
                .and_then(Value::as_str)
                .unwrap_or("v");
            let axis_key = if orient == "h" {
                axis_layout_key(
                    trace.get("xaxis").and_then(Value::as_str).unwrap_or("x"),
                    "x",
                )
            } else {
                axis_layout_key(
                    trace.get("yaxis").and_then(Value::as_str).unwrap_or("y"),
                    "y",
                )
            };
            let is_log = layout
                .get(&axis_key)
                .and_then(|axis| axis.get("type"))
                .and_then(Value::as_str)
                == Some("log");
            let ratio_base = trace
                .get("base")
                .and_then(Value::as_f64)
                .is_some_and(|b| (b - 1.0).abs() < 1e-9);
            if is_log && !ratio_base {
                ctx.push(
                    findings,
                    Kind::LogScaleBars,
                    &format!("log-bars-{name}"),
                    &format!(
                        "Bar trace `{name}` sits on logarithmic `{axis_key}`. Use dots or points on log scales instead of bars."
                    ),
                    3,
                );
            }
        }
        if trace_type == "choropleth" {
            let geo_key = trace.get("geo").and_then(Value::as_str).unwrap_or("geo");
            if let Some(proj) = layout
                .get(geo_key)
                .and_then(|g| g.pointer("/projection/type"))
                .and_then(Value::as_str)
                && matches!(proj, "mercator" | "equirectangular")
            {
                ctx.push(
                    findings,
                    Kind::NonEqualAreaChoropleth,
                    &format!("proj-{name}"),
                    &format!(
                        "Choropleth `{name}` uses `{proj}` projection, distorting high-latitude areas. Use an equal-area projection such as `natural earth`, `albers usa`, or `eckert4`."
                    ),
                    3,
                );
            }
        }
        if matches!(trace_type, "scatter" | "scattergl") {
            check_plotly_overplotting(ctx, trace, &name, findings);
            check_plotly_axis_inset(ctx, trace, layout, &name, findings);
        }
    }
}

fn check_plotly_overplotting(
    ctx: &FigureCtx<'_>,
    trace: &Value,
    name: &str,
    findings: &mut Vec<Finding>,
) {
    let mode = trace.get("mode").and_then(Value::as_str).unwrap_or("");
    if !mode.contains("markers") || mode.contains("lines") {
        return;
    }
    let opacity = trace
        .pointer("/marker/opacity")
        .or_else(|| trace.get("opacity"))
        .and_then(Value::as_f64)
        .unwrap_or(1.0);
    if opacity < 0.9 {
        return;
    }
    let (Some(xs), Some(ys)) = (
        trace.get("x").and_then(Value::as_array),
        trace.get("y").and_then(Value::as_array),
    ) else {
        return;
    };
    let mut total = 0usize;
    let mut unique: BTreeSet<(u64, u64)> = BTreeSet::new();
    for (x_val, y_val) in xs.iter().zip(ys.iter()) {
        if let (Some(xv), Some(yv)) = (x_val.as_f64(), y_val.as_f64())
            && xv.is_finite()
            && yv.is_finite()
        {
            total += 1;
            let qx = ((xv * 1e4).round() + 0.0).to_bits();
            let qy = ((yv * 1e4).round() + 0.0).to_bits();
            unique.insert((qx, qy));
        }
    }
    let dup_ratio = if total > 0 {
        usize_to_f64(total - unique.len()) / usize_to_f64(total)
    } else {
        0.0
    };
    if total >= 250 || (total >= 30 && dup_ratio >= 0.40) {
        ctx.push(
            findings,
            Kind::OverplottedScatter,
            &format!("overplot-{name}"),
            &format!(
                "Opaque scatter trace `{name}` plots {total} points ({} unique) without transparency, jitter, or 2D density binning.",
                unique.len()
            ),
            2,
        );
    }
}

fn check_plotly_axis_inset(
    ctx: &FigureCtx<'_>,
    trace: &Value,
    layout: &Value,
    name: &str,
    findings: &mut Vec<Finding>,
) {
    let mode = trace.get("mode").and_then(Value::as_str).unwrap_or("");
    if !mode.contains("markers") || mode.contains("lines") {
        return;
    }
    let has_fill = trace
        .get("fill")
        .and_then(Value::as_str)
        .is_some_and(|fill| fill != "none");
    let allows_edge = trace.get("cliponaxis").and_then(Value::as_bool) == Some(false);
    if has_fill || allows_edge {
        return;
    }
    for (short_key, prefix, coord_key) in [("xaxis", "x", "x"), ("yaxis", "y", "y")] {
        let axis_key = axis_layout_key(
            trace
                .get(short_key)
                .and_then(Value::as_str)
                .unwrap_or(prefix),
            prefix,
        );
        let Some(range) = layout
            .get(&axis_key)
            .and_then(|axis| axis.get("range"))
            .and_then(Value::as_array)
            .filter(|r| r.len() == 2)
        else {
            continue;
        };
        let (Some(lo), Some(hi)) = (range[0].as_f64(), range[1].as_f64()) else {
            continue;
        };
        let span = (hi - lo).abs();
        if span <= 0.0 {
            continue;
        }
        let Some(vals) = trace.get(coord_key).and_then(Value::as_array) else {
            continue;
        };
        let touches = vals
            .iter()
            .filter_map(Value::as_f64)
            .filter(|v| v.is_finite())
            .any(|v| (v - lo).abs() <= span * 1e-6 || (v - hi).abs() <= span * 1e-6);
        if touches {
            ctx.push(
                findings,
                Kind::DataOnAxisLine,
                &format!("axis-edge-{name}-{axis_key}"),
                &format!(
                    "Scatter trace `{name}` places points directly on the `{axis_key}` frame edge with zero inset padding. Expand the axis range slightly past the data."
                ),
                2,
            );
        }
    }
}

fn check_plotly_typography_and_compound(
    ctx: &FigureCtx<'_>,
    traces: &[&Value],
    layout: &Value,
    canvas: (Option<f64>, Option<f64>),
    acc: &PlotlyAcc,
    findings: &mut Vec<Finding>,
) {
    let min_size = canvas.0.map_or(9.0, |w| (0.01 * w).max(9.0));
    if let Some(layout_map) = layout.as_object() {
        for (key, axis) in layout_map {
            if !(key.starts_with("xaxis") || key.starts_with("yaxis")) {
                continue;
            }
            for (slot, ptr) in [
                ("tickfont", "/tickfont/size"),
                ("title font", "/title/font/size"),
            ] {
                if let Some(size) = axis.pointer(ptr).and_then(Value::as_f64)
                    && size > 0.0
                    && size < min_size
                {
                    ctx.push(
                        findings,
                        Kind::TinyAxisLabels,
                        &format!("tiny-font-{key}-{slot}"),
                        &format!(
                            "`{key}` sets {slot} size to {size:.1} px (below {min_size:.1} px minimum for legibility when scaled down)."
                        ),
                        2,
                    );
                }
            }
        }
    }
    if acc.panels.len() < 2 {
        return;
    }
    let mut series_colors: BTreeMap<String, (String, Rgb)> = BTreeMap::new();
    let mut flagged: BTreeSet<String> = BTreeSet::new();
    for trace in traces {
        let Some(raw_name) = trace
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let key = raw_name.to_ascii_lowercase();
        let Some(color_str) = trace
            .pointer("/line/color")
            .or_else(|| trace.pointer("/marker/color"))
            .or_else(|| trace.get("fillcolor"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let Some(rgb) = color::parse_color(color_str) else {
            continue;
        };
        if let Some((first_color, first_rgb)) = series_colors.get(&key) {
            if !flagged.contains(&key) && color::oklab_distance(*first_rgb, rgb) >= 0.08 {
                flagged.insert(key);
                ctx.push(
                    findings,
                    Kind::InconsistentCompoundColors,
                    &format!("compound-color-{raw_name}"),
                    &format!(
                        "Multi-panel figure assigns conflicting colors (`{first_color}` vs `{color_str}`) to series `{raw_name}` across panels."
                    ),
                    2,
                );
            }
        } else {
            series_colors.insert(key, (color_str.to_owned(), rgb));
        }
    }
}

fn check_plotly_annotations(
    ctx: &FigureCtx<'_>,
    layout: &Value,
    acc: &PlotlyAcc,
    findings: &mut Vec<Finding>,
) {
    let Some(items) = layout.get("annotations").and_then(Value::as_array) else {
        return;
    };
    let mut data_notes: Vec<(String, String, Option<&Value>, f64)> = Vec::new();
    for item in items {
        let text = plain_text(item.get("text"));
        if text.is_empty() {
            continue;
        }
        let yref = item.get("yref").and_then(Value::as_str).unwrap_or("y");
        if !yref.starts_with('y') {
            continue;
        }
        let Some(y_val) = item.get("y").and_then(Value::as_f64) else {
            continue;
        };
        let norm_ref = if yref == "y1" { "y" } else { yref };
        data_notes.push((text, norm_ref.to_owned(), item.get("x"), y_val));
    }

    for (text, yref, _, y_val) in &data_notes {
        let Some(&(lo, hi)) = acc.y_bounds.get(yref) else {
            continue;
        };
        let span = hi - lo;
        if span <= 0.0 {
            continue;
        }
        let axis_key = axis_layout_key(yref, "y");
        let has_range = layout
            .get(&axis_key)
            .and_then(|axis| axis.get("range"))
            .and_then(Value::as_array)
            .is_some_and(|r| r.len() == 2);
        let rel = (*y_val - lo) / span;
        if !has_range && (!(0.05..=0.95).contains(&rel)) {
            ctx.push(
                findings,
                Kind::LabelCollision,
                &format!("edge-label-{text}"),
                &format!(
                    "Annotation `{text}` sits on the `{axis_key}` edge without explicit range padding and risks colliding with the axis or ticks."
                ),
                2,
            );
        }
    }

    for (idx, (t1, yref1, x1, y1)) in data_notes.iter().enumerate() {
        for (t2, yref2, x2, y2) in &data_notes[idx + 1..] {
            if yref1 != yref2 || x1.is_none() || x1 != x2 {
                continue;
            }
            if let Some(&(lo, hi)) = acc.y_bounds.get(yref1)
                && hi > lo
                && (y1 - y2).abs() / (hi - lo) < 0.08
            {
                ctx.push(
                    findings,
                    Kind::LabelCollision,
                    &format!("overlap-label-{t1}-{t2}"),
                    &format!(
                        "Annotations `{t1}` and `{t2}` sit within 8% of the y-span at the same x coordinate and risk overlapping."
                    ),
                    2,
                );
            }
        }
    }
}

fn is_dark_or_heavy_grid(axis: &Value) -> bool {
    let width = axis.get("gridwidth").and_then(Value::as_f64).unwrap_or(1.0);
    if width >= 1.5 {
        return true;
    }
    let Some(color_str) = axis.get("gridcolor").and_then(Value::as_str) else {
        return true;
    };
    let lower = color_str.trim().to_ascii_lowercase();
    if lower.starts_with("rgba(")
        && let Some(alpha) = lower
            .trim_end_matches(')')
            .rsplit(',')
            .next()
            .and_then(|part| part.trim().parse::<f64>().ok())
        && alpha <= 0.25
    {
        return false;
    }
    color::parse_color(&lower).is_some_and(|rgb| {
        let lum = 0.2126 * rgb.r + 0.7152 * rgb.g + 0.0722 * rgb.b;
        lum < 0.75
    })
}

fn check_plotly_single_axis(
    ctx: &FigureCtx<'_>,
    key: &str,
    axis: &Value,
    acc: &PlotlyAcc,
    axis_titles: &mut Vec<String>,
    findings: &mut Vec<Finding>,
) -> bool {
    let axis_title = plain_text(axis.pointer("/title/text").or_else(|| axis.get("title")));
    if !axis_title.is_empty() {
        if looks_like_identifier(&axis_title) {
            ctx.push(
                findings,
                Kind::ColumnNameLabel,
                &format!("col-label-{key}"),
                &format!(
                    "`{key}` title `{axis_title}` looks like a raw column identifier. Spell out axis labels in plain words with units."
                ),
                2,
            );
        }
        axis_titles.push(axis_title);
    }
    let mirror_boxed = axis.get("mirror").and_then(Value::as_bool) == Some(true)
        || axis
            .get("mirror")
            .and_then(Value::as_str)
            .is_some_and(|m| matches!(m, "true" | "all" | "ticks" | "allticks"));
    if mirror_boxed {
        ctx.push(
            findings,
            Kind::BoxedFrame,
            &format!("mirror-{key}"),
            &format!(
                "`{key}.mirror` encloses the chart in a non-data box frame. Use open axes or a range frame."
            ),
            1,
        );
    }
    let grid_on = axis.get("showgrid").and_then(Value::as_bool) == Some(true);
    if grid_on && is_dark_or_heavy_grid(axis) {
        ctx.push(
            findings,
            Kind::HeavyGrid,
            &format!("heavy-grid-{key}"),
            &format!(
                "`{key}` enables an unmuted or heavy grid. Suppress the grid or style it faintly with low contrast."
            ),
            2,
        );
    }
    if let Some(angle) = axis.get("tickangle").and_then(Value::as_f64)
        && angle.abs() > 0.0
        && (angle.abs() % 180.0) > 0.0
    {
        ctx.push(
            findings,
            Kind::RotatedTicks,
            &format!("tickangle-{key}"),
            &format!("`{key}` tick labels are rotated by {angle:.0} degrees."),
            2,
        );
    }
    if key.starts_with("yaxis")
        && acc.has_bar_or_area
        && let Some(range) = axis.get("range").and_then(Value::as_array)
        && range.len() == 2
        && let (Some(lo), Some(hi)) = (range[0].as_f64(), range[1].as_f64())
        && lo > 0.0
        && hi > lo
    {
        ctx.push(
            findings,
            Kind::NonZeroBaseline,
            &format!("nonzero-{key}"),
            &format!("Bar or area `{key}` range starts at {lo} instead of zero."),
            3,
        );
    }
    if let Some(tickvals) = axis.get("tickvals").and_then(Value::as_array)
        && acc.total_values > 0
        && tickvals.len() > acc.total_values
    {
        ctx.push(
            findings,
            Kind::ExcessTicks,
            &format!("excess-ticks-{key}"),
            &format!(
                "`{key}` draws {} explicit ticks for only {} data values.",
                tickvals.len(),
                acc.total_values
            ),
            2,
        );
    }
    grid_on
}

fn plotly_trace_count(trace: &Value, trace_type: &str) -> usize {
    if matches!(
        trace_type,
        "pie" | "sunburst" | "treemap" | "funnelarea" | "indicator"
    ) {
        return trace
            .get("values")
            .or_else(|| trace.get("labels"))
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
    }
    if trace_type == "bar" {
        let key = if trace.get("orientation").and_then(Value::as_str) == Some("h") {
            "x"
        } else {
            "y"
        };
        return trace.get(key).and_then(Value::as_array).map_or(0, Vec::len);
    }
    if matches!(trace_type, "heatmap" | "contour" | "surface") {
        return trace.get("z").and_then(Value::as_array).map_or(0, |rows| {
            rows.iter()
                .map(|row| row.as_array().map_or(1, Vec::len))
                .sum()
        });
    }
    trace
        .get("x")
        .or_else(|| trace.get("y"))
        .and_then(Value::as_array)
        .map_or(0, Vec::len)
}

fn median_banking_angle(
    xs: &[Value],
    ys: &[Value],
    width: f64,
    height: f64,
    axis_spans: (Option<f64>, Option<f64>),
) -> Option<f64> {
    let pairs: Vec<(f64, f64)> = xs
        .iter()
        .zip(ys.iter())
        .enumerate()
        .filter_map(|(idx, (x, y))| {
            let xv = x.as_f64().unwrap_or_else(|| usize_to_f64(idx));
            let yv = y.as_f64()?;
            (xv.is_finite() && yv.is_finite()).then_some((xv, yv))
        })
        .collect();
    if pairs.len() <= BANKING_MIN_SEGMENTS {
        return None;
    }
    let (mut min_x, mut max_x) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut min_y, mut max_y) = (f64::INFINITY, f64::NEG_INFINITY);
    for &(x, y) in &pairs {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    let span_x = axis_spans.0.unwrap_or(max_x - min_x);
    let span_y = axis_spans.1.unwrap_or(max_y - min_y);
    if span_x <= 0.0 || span_y <= 0.0 {
        return None;
    }
    let mut angles: Vec<f64> = pairs
        .windows(2)
        .filter_map(|seg| {
            let dx = ((seg[1].0 - seg[0].0) / span_x) * width;
            let dy = ((seg[1].1 - seg[0].1) / span_y) * height;
            (dx.abs() > 1e-9 || dy.abs() > 1e-9).then(|| dy.abs().atan2(dx.abs()).to_degrees())
        })
        .collect();
    if angles.len() < BANKING_MIN_SEGMENTS {
        return None;
    }
    angles.sort_by(f64::total_cmp);
    Some(angles[angles.len() / 2])
}

/// Analyzes a Plotly `go.Table` trace against Tufte's tabular presentation rules.
fn analyze_plotly_table(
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

fn check_numeric_precision(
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

/// Analyzes a rendered HTML table `{ html }` from great-tables, a pandas Styler or an HTML string.
fn analyze_html_table(ctx: &FigureCtx<'_>, spec: &Value, findings: &mut Vec<Finding>) -> Value {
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
fn analyze_ag_grid(ctx: &FigureCtx<'_>, spec: &Value, findings: &mut Vec<Finding>) -> Value {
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

/// Analyzes raw Matplotlib/Seaborn measurements extracted by `py/figure_facts.py`.
fn analyze_matplotlib(ctx: &FigureCtx<'_>, raw: &Value, findings: &mut Vec<Finding>) -> Value {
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
