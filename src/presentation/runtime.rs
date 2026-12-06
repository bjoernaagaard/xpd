//! Runtime adapter execution and unified Rust-native fact analysis for Plotly charts,
//! Plotly `go.Table`, AG Grid specs (Python `dash_ag_grid` and React/TS `ag-grid`), and
//! Matplotlib/Seaborn figures.

mod html_grid;
mod matplotlib;
mod plotly_chart;
mod plotly_table;

use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::LazyLock;

use anyhow::{Context as _, Result, bail};
use regex::Regex;
use serde_json::{Value, json};

use crate::ledger::adapter_runner::invoke_adapter;
use crate::ledger::{AdapterPolicy, FindingPlace};
use crate::venv;

use super::color;
use super::inventory::PresentationWorkflow;
use super::{Finding, Kind};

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
            "ag-grid" => html_grid::analyze_ag_grid(&ctx, spec, &mut figure_findings),
            "great-tables" | "pandas-styler" | "html-table" => {
                html_grid::analyze_html_table(&ctx, spec, &mut figure_findings)
            }
            "matplotlib" => matplotlib::analyze_matplotlib(
                &ctx,
                entry.get("raw").unwrap_or(&Value::Null),
                &mut figure_findings,
            ),
            _ => plotly_chart::analyze_plotly(&ctx, spec, &mut figure_findings),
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
