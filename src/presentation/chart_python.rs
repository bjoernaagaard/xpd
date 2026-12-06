//! Static figure detection and Tufte checks on Python ASTs for Plotly (including `go.Table`),
//! Dash (`dcc.Graph`, `dash_ag_grid.AgGrid`), Matplotlib, Seaborn, and pandas.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use crate::ledger::{self, FindingPlace};
use crate::source;
use crate::syntax::{self, Node, Root};
use crate::workspace::Workspace;

use super::{
    AgGridColumn, AgGridDialect, Figure, Finding, Kind, LineFindingSink, inspect_ag_grid_columns,
    inspect_ag_grid_options_text, inspect_table_headers, is_all_caps, is_rainbow_scale,
    legend_inside_plot, looks_like_identifier, route_for,
};

const PYTHON_AG_GRID_DIALECT: AgGridDialect = AgGridDialect {
    key_prefix: "ag-grid",
    true_token: "True",
    header_evidence: |hdr| {
        format!(
            "AG Grid `headerName=\"{hdr}\"` is a raw identifier or all-caps label. Spell out headers in sentence case with units."
        )
    },
    field_evidence: |fld| {
        format!(
            "AG Grid column `field=\"{fld}\"` has no `headerName`. Spell out the column header with units."
        )
    },
    align_hint: "Set `type=\"numericColumn\"` or `type=\"rightAligned\"`.",
    alpha_order_suffix: "Order rows by content or value rather than alphabetically.",
    col_border_evidence: "AG Grid enables vertical `columnBorder` lines. Remove vertical gridlines and rely on alignment and horizontal group dividers.",
    zebra_evidence: "AG Grid sets `oddRowBackgroundColor` zebra striping. Use plain backgrounds with subtle horizontal topical dividers.",
};

/// Chart libraries whose calls xpd does not parse statically, still listed when imported.
const OTHER_LIBRARIES: [&str; 7] = [
    "altair",
    "bokeh",
    "holoviews",
    "hvplot",
    "plotnine",
    "pyecharts",
    "pygal",
];

/// What static Python inspection extracts from one file.
#[derive(Debug, Default)]
pub(crate) struct PythonSurvey {
    pub(crate) libraries: Vec<&'static str>,
    pub(crate) figures: Vec<Figure>,
    pub(crate) findings: Vec<Finding>,
}

const SYM_SETS_TEMPLATE: u16 = 1 << 0;
const SYM_HIDES_LEGEND: u16 = 1 << 1;
const SYM_DIRECT_LABELS: u16 = 1 << 2;
const SYM_CLEAN_X_TITLE: u16 = 1 << 3;
const SYM_CLEAN_Y_TITLE: u16 = 1 << 4;
const SYM_BAR_OR_AREA: u16 = 1 << 5;
const SYM_MPL_MARK: u16 = 1 << 6;
const SYM_REPORTED_MPL_BOX: u16 = 1 << 7;
const SYM_REPORTED_PLOTLY_TEMPLATE: u16 = 1 << 8;
const SYM_SETS_TITLE: u16 = 1 << 9;
const SYM_REPORTED_TITLE: u16 = 1 << 10;

const FILE_MODULE_TEMPLATE: u8 = 1 << 0;
const FILE_LOCAL_TEMPLATE: u8 = 1 << 1;
const FILE_STREAMLIT: u8 = 1 << 2;
const FILE_MPL_DESPINE: u8 = 1 << 3;
const FILE_PACK_TEMPLATE: u8 = 1 << 4;
const FILE_SOURCE_NOTE: u8 = 1 << 5;
/// A string literal that reads as a source note, such as "Source: finance ledger" or "Data: ONS".
static SOURCE_NOTE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:sources?|data|method|notes?|credits?)\s*:")
        .expect("valid source note regex")
});
const FILE_PAGE_HOST: u8 = 1 << 6;
const FILE_REPORTED_SOURCE: u8 = 1 << 7;

/// Per-symbol static context collected in one pass before inspecting individual chart calls.
#[derive(Default)]
struct SymbolContext {
    flags: u16,
}

impl SymbolContext {
    fn has(&self, flag: u16) -> bool {
        (self.flags & flag) != 0
    }

    fn set(&mut self, flag: u16) {
        self.flags |= flag;
    }
}

/// File-wide static context needed to avoid false positives when another symbol sets defaults.
struct FileContext {
    flags: u8,
    symbols: HashMap<String, SymbolContext>,
    /// The first float literal with three or more decimal places inside a `DataFrame(...)` call,
    /// which a table of that frame prints in full unless its cells set a `format`.
    long_decimal: Option<String>,
}

impl FileContext {
    fn has(&self, flag: u8) -> bool {
        (self.flags & flag) != 0
    }

    fn set(&mut self, flag: u8) {
        self.flags |= flag;
    }

    fn sym_has(&self, symbol: &str, flag: u16) -> bool {
        self.symbols.get(symbol).is_some_and(|sym| sym.has(flag))
    }
}

fn collect_pack_findings(
    path: &Path,
    shown: &str,
    tracked: &str,
    text: &str,
    workspace: Option<&Workspace>,
    findings: &mut Vec<Finding>,
) -> HashSet<(Kind, usize)> {
    let mut pack_lines: HashSet<(Kind, usize)> = HashSet::new();
    let Some(workspace) = workspace else {
        return pack_lines;
    };
    let linted = workspace.analyze(source::File::on_disk(path), text);
    for found in &linted.found {
        let issue = found.issue();
        let rule_id = issue.id.to_string();
        let Some(rule_name) = rule_id.strip_prefix("plotly/") else {
            continue;
        };
        let Some(kind) = Kind::of_plotly_rule(rule_name) else {
            continue;
        };
        let line = issue.position.map_or(1, |pos| pos.line);
        pack_lines.insert((kind, line));
        findings.push(Finding {
            kind,
            key: format!("{tracked}\nplotly/{rule_name}\n{}", issue.message),
            places: vec![FindingPlace::line(shown, line)],
            evidence: format!("`plotly/{rule_name}`: {}", issue.message),
            weight: 3,
        });
    }
    pack_lines
}

/// Surveys one Python file for figures, plotly pack rule issues, and cross-library static findings.
pub(crate) fn survey_file(
    path: &Path,
    shown: &str,
    tracked: &str,
    text: &str,
    root: &Root,
    workspace: Option<&Workspace>,
) -> PythonSurvey {
    let names = imported(root);
    let modules: BTreeSet<&str> = names
        .values()
        .map(|module| module.split('.').next().unwrap_or_default())
        .collect();

    let mut figures = Vec::new();
    let mut findings = Vec::new();
    let mut symbol_ordinals: HashMap<(String, &'static str), usize> = HashMap::new();
    let hidden_legend_receivers = collect_hidden_legend_receivers(root, &modules);
    let mut file_ctx = collect_file_context(root, &modules, text);
    let pack_lines = collect_pack_findings(path, shown, tracked, text, workspace, &mut findings);
    if pack_lines
        .iter()
        .any(|(kind, _)| *kind == Kind::DefaultTemplate)
    {
        file_ctx.set(FILE_PACK_TEMPLATE);
    }

    for call in root.root().dfs().filter(|node| node.kind() == "call") {
        let Some(function) = call.field("function") else {
            continue;
        };
        let written: String = function
            .text()
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect();
        let line = call.start_pos().line() + 1;
        let resolved = resolve(&written, &names);
        let symbol = enclosing_symbol(&call);

        for (kind, library) in classify(&written, resolved.as_deref(), &call, &modules) {
            let nth = symbol_ordinals
                .entry((symbol.clone(), kind))
                .and_modify(|count| *count += 1)
                .or_insert(1);
            let fig_key = format!("{tracked}\n{symbol}\n{kind}");
            let id = ledger::finding_id("figure", &fig_key, *nth);
            figures.push(Figure {
                id,
                file: shown.to_owned(),
                tracked: tracked.to_owned(),
                line,
                symbol: symbol.clone(),
                call: written.clone(),
                kind,
                library,
                route: route_for(kind),
            });
            inspect_headline_and_source(&figures[figures.len() - 1], &mut file_ctx, &mut findings);
        }

        let before = findings.len();
        inspect_call(
            &written,
            resolved.as_deref(),
            &call,
            &modules,
            &symbol,
            &hidden_legend_receivers,
            &mut file_ctx,
            shown,
            tracked,
            line,
            &mut findings,
        );
        let mut idx = before;
        while idx < findings.len() {
            let finding_line = findings[idx]
                .places
                .first()
                .and_then(|place| place.line)
                .unwrap_or(line);
            if pack_lines.contains(&(findings[idx].kind, finding_line)) {
                findings.remove(idx);
            } else {
                idx += 1;
            }
        }
    }

    let mut libraries: BTreeSet<&'static str> = figures.iter().map(|fig| fig.library).collect();
    for library in ["plotly", "dash", "great_tables", "matplotlib", "seaborn"]
        .into_iter()
        .chain(OTHER_LIBRARIES)
    {
        if modules.contains(library) {
            libraries.insert(library);
        }
    }
    if modules.contains("dash_ag_grid") {
        libraries.insert("ag-grid");
    }

    PythonSurvey {
        libraries: libraries.into_iter().collect(),
        figures,
        findings,
    }
}

/// Reports a chart drawn in a symbol that sets no title, once per symbol, and a file whose charts
/// name no data source, once per file. Page hosts such as Dash and Streamlit set headlines in the
/// page, so their charts are not asked for a title, and tables have checks of their own.
fn inspect_headline_and_source(
    figure: &Figure,
    file_ctx: &mut FileContext,
    findings: &mut Vec<Finding>,
) {
    if figure.kind == "table"
        || !matches!(
            figure.library,
            "plotly" | "matplotlib" | "seaborn" | "pandas"
        )
    {
        return;
    }
    let (written, symbol) = (&figure.call, &figure.symbol);
    let place = || vec![FindingPlace::line(&figure.file, figure.line)];
    if !file_ctx.has(FILE_PAGE_HOST)
        && let Some(sym) = file_ctx
            .symbols
            .get_mut(symbol)
            .filter(|sym| !sym.has(SYM_SETS_TITLE))
        && !sym.has(SYM_REPORTED_TITLE)
    {
        sym.set(SYM_REPORTED_TITLE);
        findings.push(Finding {
            kind: Kind::MissingTitle,
            key: format!("{}\nmissing-title\n{symbol}", figure.tracked),
            places: place(),
            evidence: format!(
                "`{written}` in `{symbol}` draws a figure with no title. Put the takeaway in a headline, with `title=\"...\"` in plotly or pandas and `ax.set_title(\"...\")` in Matplotlib, so the reader knows what to see first."
            ),
            weight: 2,
        });
    }
    if !file_ctx.has(FILE_REPORTED_SOURCE) && !file_ctx.has(FILE_SOURCE_NOTE) {
        file_ctx.set(FILE_REPORTED_SOURCE);
        findings.push(Finding {
            kind: Kind::MissingSource,
            key: format!("{}\nmissing-source", figure.tracked),
            places: place(),
            evidence: format!(
                "`{written}` draws a figure, and no text in this file names the data source. Add a source note such as an annotation reading \"Source: ...\" below the figure."
            ),
            weight: 2,
        });
    }
}

/// Whether `node` is a float literal with three or more decimal places, such as `3.14159`.
fn is_long_decimal(node: &Node<'_>) -> bool {
    node.kind() == "float"
        && node.text().split_once('.').is_some_and(|(_, decimals)| {
            decimals.chars().take_while(char::is_ascii_digit).count() >= 3
        })
}

/// Whether `node` sits inside the arguments of a `DataFrame(...)` call.
fn in_data_frame(node: &Node<'_>) -> bool {
    let mut current = node.parent();
    while let Some(parent) = current {
        match &*parent.kind() {
            "call"
                if parent
                    .field("function")
                    .is_some_and(|f| f.text().ends_with("DataFrame")) =>
            {
                return true;
            }
            "function_definition" | "module" => return false,
            _ => current = parent.parent(),
        }
    }
    false
}

fn collect_file_context(root: &Root, modules: &BTreeSet<&str>, text: &str) -> FileContext {
    let mut ctx = FileContext {
        flags: 0,
        symbols: HashMap::new(),
        long_decimal: None,
    };
    let mut callees: HashMap<String, Vec<String>> = HashMap::new();
    if modules.contains("streamlit") || text.contains("streamlit") {
        ctx.set(FILE_STREAMLIT);
    }
    if text.contains(".spines") || text.contains("despine") {
        ctx.set(FILE_MPL_DESPINE);
    }
    if modules.contains("dash") || ctx.has(FILE_STREAMLIT) {
        ctx.set(FILE_PAGE_HOST);
    }
    for node in root.root().dfs() {
        if node.kind() == "assignment"
            && let Some(left) = node.field("left")
        {
            let lhs: String = left.text().chars().filter(|c| !c.is_whitespace()).collect();
            if lhs.ends_with(".templates.default") || lhs.ends_with(".defaults.template") {
                ctx.set(FILE_MODULE_TEMPLATE);
            }
        } else if node.kind() == "call" {
            record_call_context(&node, modules, &mut ctx, &mut callees);
        } else if node.kind() == "string" && SOURCE_NOTE_RE.is_match(&node.text()) {
            ctx.set(FILE_SOURCE_NOTE);
        } else if ctx.long_decimal.is_none() && is_long_decimal(&node) && in_data_frame(&node) {
            ctx.long_decimal = Some(node.text().to_string());
        }
    }
    propagate_helper_flag(&mut ctx, &callees, SYM_SETS_TEMPLATE);
    propagate_helper_flag(&mut ctx, &callees, SYM_SETS_TITLE);
    ctx
}

/// Marks a caller with `flag` when a helper it calls has it, and a helper with `flag` when every
/// caller of it has it, until nothing changes.
fn propagate_helper_flag(ctx: &mut FileContext, callees: &HashMap<String, Vec<String>>, flag: u16) {
    let mut callers_of: HashMap<String, Vec<String>> = HashMap::new();
    for (caller, targets) in callees {
        for callee in targets {
            callers_of
                .entry(callee.clone())
                .or_default()
                .push(caller.clone());
        }
    }
    loop {
        let mut changed = false;
        for (caller, targets) in callees {
            let calls_flagged_helper = targets
                .iter()
                .any(|callee| ctx.symbols.get(callee).is_some_and(|sym| sym.has(flag)));
            if calls_flagged_helper {
                let entry = ctx.symbols.entry(caller.clone()).or_default();
                if !entry.has(flag) {
                    entry.set(flag);
                    changed = true;
                }
            }
        }
        for (callee, callers) in &callers_of {
            let all_callers_flagged = !callers.is_empty()
                && callers
                    .iter()
                    .all(|caller| ctx.symbols.get(caller).is_some_and(|sym| sym.has(flag)));
            if all_callers_flagged {
                let entry = ctx.symbols.entry(callee.clone()).or_default();
                if !entry.has(flag) {
                    entry.set(flag);
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
}

/// The title flags the call `node`, whose method is `method`, sets: `SYM_SETS_TITLE` when it gives
/// a figure its title, and `SYM_CLEAN_X_TITLE` or `SYM_CLEAN_Y_TITLE` when it names an axis in
/// words. A figure title is a `title` keyword on a figure or layout call (not on an axis, trace
/// or legend update), Matplotlib `set_title`, `title` or `suptitle`, or `title_text` or
/// `layout_title_text`.
fn title_flags(node: &Node<'_>, method: &str) -> u16 {
    let mut flags = 0;
    if matches!(method, "set_title" | "title" | "suptitle")
        || ((!method.starts_with("update_") || method == "update_layout")
            && ["title", "title_text", "layout_title_text"]
                .iter()
                .any(|key| syntax::keyword_arg(node, key).is_some()))
    {
        flags |= SYM_SETS_TITLE;
    }
    if matches!(method, "update_layout" | "Layout" | "Figure") {
        if py_mapping_value(node, "xaxis_title")
            .and_then(|v| syntax::string_literal(&v))
            .is_some_and(|title| !looks_like_identifier(&title))
        {
            flags |= SYM_CLEAN_X_TITLE;
        }
        if py_mapping_value(node, "yaxis_title")
            .and_then(|v| syntax::string_literal(&v))
            .is_some_and(|title| !looks_like_identifier(&title))
        {
            flags |= SYM_CLEAN_Y_TITLE;
        }
    }
    if method == "update_xaxes"
        && py_mapping_value(node, "title_text")
            .or_else(|| py_mapping_value(node, "title"))
            .and_then(|v| syntax::string_literal(&v))
            .is_some_and(|title| !looks_like_identifier(&title))
    {
        flags |= SYM_CLEAN_X_TITLE;
    }
    if method == "update_yaxes"
        && py_mapping_value(node, "title_text")
            .or_else(|| py_mapping_value(node, "title"))
            .and_then(|v| syntax::string_literal(&v))
            .is_some_and(|title| !looks_like_identifier(&title))
    {
        flags |= SYM_CLEAN_Y_TITLE;
    }
    flags
}

fn record_callee(callees: &mut HashMap<String, Vec<String>>, symbol: &str, written: &str) {
    if !written.contains('.') {
        callees
            .entry(symbol.to_owned())
            .or_default()
            .push(written.to_owned());
    } else if let Some(self_method) = written.strip_prefix("self.")
        && !self_method.contains('.')
    {
        callees
            .entry(symbol.to_owned())
            .or_default()
            .push(self_method.to_owned());
    }
}

fn record_call_context(
    node: &Node<'_>,
    modules: &BTreeSet<&str>,
    ctx: &mut FileContext,
    callees: &mut HashMap<String, Vec<String>>,
) {
    let Some(function) = node.field("function") else {
        return;
    };
    let written: String = function
        .text()
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    let method = written.rsplit('.').next().unwrap_or(&written);
    let symbol = enclosing_symbol(node);
    record_callee(callees, &symbol, &written);
    let mut sets_local_template = false;
    let entry = ctx.symbols.entry(symbol).or_default();

    if syntax::keyword_arg(node, "template").is_some()
        || syntax::keyword_arg(node, "layout_template").is_some()
        || syntax::keyword_arg(node, "plot_bgcolor").is_some()
    {
        entry.set(SYM_SETS_TEMPLATE);
        sets_local_template = true;
    }
    if py_mapping_value(node, "showlegend").is_some_and(|v| v.text().trim() == "False")
        || py_mapping_value(node, "legend")
            .and_then(|legend| py_mapping_value(&legend, "visible"))
            .is_some_and(|v| v.text().trim() == "False")
    {
        entry.set(SYM_HIDES_LEGEND);
    }
    if matches!(method, "add_annotation" | "annotate" | "text" | "figtext")
        || syntax::keyword_arg(node, "text").is_some()
        || syntax::keyword_arg(node, "text_auto").is_some()
        || syntax::keyword_arg(node, "texttemplate").is_some()
        || syntax::keyword_arg(node, "textposition").is_some()
        || syntax::keyword_arg(node, "mode")
            .and_then(|v| syntax::string_literal(&v))
            .is_some_and(|m| m.contains("text"))
    {
        entry.set(SYM_DIRECT_LABELS);
    }
    entry.set(title_flags(node, method));
    if matches!(
        method,
        "bar" | "barh" | "Bar" | "hist" | "histogram" | "fill_between" | "stackplot" | "area"
    ) {
        entry.set(SYM_BAR_OR_AREA);
    }
    if (modules.contains("matplotlib") || modules.contains("seaborn"))
        && matches!(
            method,
            "plot"
                | "bar"
                | "barh"
                | "hist"
                | "scatter"
                | "boxplot"
                | "violinplot"
                | "fill_between"
                | "stackplot"
                | "errorbar"
                | "lineplot"
                | "barplot"
                | "scatterplot"
                | "histplot"
        )
    {
        entry.set(SYM_MPL_MARK);
    }
    if sets_local_template {
        ctx.set(FILE_LOCAL_TEMPLATE);
    }
}

fn is_inside_loop(node: &Node<'_>) -> bool {
    let mut current = node.parent();
    while let Some(parent) = current {
        match parent.kind().as_ref() {
            "for_statement" | "while_statement" => return true,
            "function_definition" | "class_definition" => return false,
            _ => current = parent.parent(),
        }
    }
    false
}

/// Name of the nearest enclosing Python function or class, or `<module>` at top level.
fn enclosing_symbol(node: &Node<'_>) -> String {
    let mut current = node.parent();
    while let Some(parent) = current {
        if matches!(
            parent.kind().as_ref(),
            "function_definition" | "class_definition"
        ) && let Some(name) = parent.field("name")
        {
            return name.text().to_string();
        }
        current = parent.parent();
    }
    "<module>".to_owned()
}

/// The dotted module or name that each imported name of `root` stands for.
fn imported(root: &Root) -> HashMap<String, String> {
    let mut names = HashMap::new();
    for import in root.root().dfs() {
        match &*import.kind() {
            "import_statement" => {
                for name in import.field_children("name") {
                    if name.kind() == "aliased_import" {
                        if let (Some(module), Some(alias)) =
                            (name.field("name"), name.field("alias"))
                        {
                            names.insert(alias.text().to_string(), module.text().to_string());
                        }
                    } else {
                        let text = name.text().to_string();
                        let head = text.split('.').next().unwrap_or_default().to_owned();
                        names.insert(head.clone(), head);
                    }
                }
            }
            "import_from_statement" => {
                let Some(module) = import
                    .field("module_name")
                    .filter(|module| module.kind() == "dotted_name")
                else {
                    continue;
                };
                let module = module.text().to_string();
                for name in import.field_children("name") {
                    let (target, alias) = if name.kind() == "aliased_import" {
                        let (Some(target), Some(alias)) = (name.field("name"), name.field("alias"))
                        else {
                            continue;
                        };
                        (target.text().to_string(), alias.text().to_string())
                    } else {
                        (name.text().to_string(), name.text().to_string())
                    };
                    names.insert(alias, format!("{module}.{target}"));
                }
            }
            _ => {}
        }
    }
    names
}

/// The dotted name that `written` calls, when its first name is imported.
fn resolve(written: &str, names: &HashMap<String, String>) -> Option<String> {
    let (head, rest) = written.split_once('.').unwrap_or((written, ""));
    let module = names.get(head)?;
    Some(if rest.is_empty() {
        module.clone()
    } else {
        format!("{module}.{rest}")
    })
}

/// The figure kinds and library of a Python call.
fn classify(
    written: &str,
    resolved: Option<&str>,
    call: &Node<'_>,
    modules: &BTreeSet<&str>,
) -> Vec<(&'static str, &'static str)> {
    let method = written.rsplit('.').next().unwrap_or(written);
    let mut found = Vec::new();
    if let Some(name) = resolved {
        let last = name.rsplit('.').next().unwrap_or(name);
        if let Some(function) = name.strip_prefix("plotly.express.") {
            if let Some(kind) = express_kind(function) {
                found.push((kind, "plotly"));
            }
            if ["facet_col", "facet_row", "animation_frame"]
                .iter()
                .any(|key| syntax::keyword_arg(call, key).is_some())
            {
                found.push(("panels", "plotly"));
            }
        } else if name.starts_with("plotly.graph_objects.")
            || name.starts_with("plotly.graph_objs.")
        {
            if let Some(kind) = trace_kind(&last.to_lowercase(), call) {
                found.push((graph_layout_kind(kind, modules), "plotly"));
            }
        } else if name.starts_with("networkx.draw") {
            found.push(("network", "matplotlib"));
        } else if name == "plotly.subplots.make_subplots" {
            found.push(("panels", "plotly"));
        } else if name == "dash.Dash" || name == "dash.dcc.Graph" {
            found.push(("panels", "dash"));
        } else if name == "dash_ag_grid.AgGrid" {
            found.push(("table", "ag-grid"));
        } else if name == "great_tables.GT" {
            found.push(("table", "great_tables"));
        } else if let Some(function) = name.strip_prefix("seaborn.") {
            if let Some(kind) = seaborn_kind(function) {
                found.push((kind, "seaborn"));
            }
        } else if name.starts_with("matplotlib.")
            && let Some(kind) = matplotlib_kind(last, call)
        {
            found.push((kind, "matplotlib"));
        }
        return found;
    }
    if !written.contains('.') {
        return found;
    }
    if modules.contains("plotly")
        && let Some(kind) = method
            .strip_prefix("add_")
            .and_then(|trace| trace_kind(trace, call))
    {
        found.push((graph_layout_kind(kind, modules), "plotly"));
        return found;
    }
    if modules.contains("pandas")
        && (written.contains(".plot.")
            || (method == "plot"
                && !modules.contains("matplotlib")
                && !modules.contains("seaborn")))
    {
        let kind = if method == "plot" {
            syntax::keyword_arg(call, "kind")
                .and_then(|kind| syntax::string_literal(&kind))
                .unwrap_or_else(|| "line".to_owned())
        } else {
            method.to_owned()
        };
        if let Some(kind) = pandas_kind(&kind) {
            found.push((kind, "pandas"));
        }
        return found;
    }
    if (modules.contains("matplotlib") || modules.contains("seaborn"))
        && let Some(kind) = matplotlib_kind(method, call)
    {
        found.push((kind, "matplotlib"));
    }
    found
}

/// Dispatches static Tufte checks on one Python call.
#[expect(
    clippy::too_many_arguments,
    reason = "internal per-call AST inspector sharing parsed file metadata"
)]
fn inspect_call(
    written: &str,
    resolved: Option<&str>,
    call: &Node<'_>,
    modules: &BTreeSet<&str>,
    symbol: &str,
    hidden_legend_receivers: &HashSet<(String, String)>,
    file_ctx: &mut FileContext,
    shown: &str,
    tracked: &str,
    line: usize,
    findings: &mut Vec<Finding>,
) {
    let method = written.rsplit('.').next().unwrap_or(written);
    if resolved.is_some_and(|name| {
        name == "plotly.graph_objects.Table" || name == "plotly.graph_objs.Table"
    }) || (modules.contains("plotly") && method == "add_table")
    {
        inspect_plotly_table(call, symbol, file_ctx, shown, tracked, line, findings);
        return;
    }
    if resolved == Some("dash_ag_grid.AgGrid") {
        inspect_dash_ag_grid(call, shown, tracked, line, findings);
        return;
    }
    if modules.contains("plotly") && resolved.is_none_or(|name| name.starts_with("plotly.")) {
        inspect_plotly_call(
            written, resolved, method, call, symbol, file_ctx, shown, tracked, line, findings,
        );
        if let Some(evidence) = inspect_plotly_legend_placement(
            written,
            resolved,
            method,
            call,
            symbol,
            hidden_legend_receivers,
        ) {
            findings.push(Finding {
                kind: Kind::LegendInsidePlot,
                key: format!("{tracked}\n{written}\nlegend-inside-plot"),
                places: vec![FindingPlace::line(shown, line)],
                evidence,
                weight: 2,
            });
        }
    }
    if !(modules.contains("matplotlib")
        || modules.contains("seaborn")
        || modules.contains("pandas"))
    {
        return;
    }
    let is_mpl_or_pd = resolved.is_none_or(|name| {
        name.starts_with("matplotlib.")
            || name.starts_with("seaborn.")
            || name.starts_with("pandas.")
    });
    if is_mpl_or_pd {
        inspect_mpl_encoding(written, method, call, shown, tracked, line, findings);
        inspect_mpl_layout(
            written, resolved, method, call, symbol, file_ctx, shown, tracked, line, findings,
        );
        if method == "legend"
            && is_mpl_axes_legend_call(written, resolved)
            && py_mapping_value(call, "loc")
                .and_then(|v| syntax::string_literal(&v))
                .as_deref()
                == Some("center")
            && syntax::keyword_arg(call, "bbox_to_anchor").is_none()
        {
            findings.push(Finding {
                kind: Kind::LegendInsidePlot,
                key: format!("{tracked}\n{written}\nlegend-inside-plot"),
                places: vec![FindingPlace::line(shown, line)],
                evidence: r#"Matplotlib legend explicitly uses `loc="center"` inside the plot."#
                    .to_owned(),
                weight: 2,
            });
        }
    }
}

fn collect_hidden_legend_receivers(
    root: &Root,
    modules: &BTreeSet<&str>,
) -> HashSet<(String, String)> {
    let mut hidden = HashSet::new();
    if !modules.contains("plotly") {
        return hidden;
    }
    for call in root.root().dfs().filter(|node| node.kind() == "call") {
        let Some(function) = call.field("function") else {
            continue;
        };
        let written: String = function
            .text()
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect();
        let Some(receiver) = written.strip_suffix(".update_layout") else {
            continue;
        };
        let hides_showlegend = py_mapping_value(&call, "showlegend")
            .is_some_and(|value| value.text().trim() == "False");
        let hides_legend = py_mapping_value(&call, "legend")
            .and_then(|legend| py_mapping_value(&legend, "visible"))
            .is_some_and(|value| value.text().trim() == "False");
        if hides_showlegend || hides_legend {
            hidden.insert((enclosing_symbol(&call), receiver.to_owned()));
        }
    }
    hidden
}

fn is_mpl_axes_legend_call(written: &str, resolved: Option<&str>) -> bool {
    if resolved == Some("matplotlib.pyplot.legend") {
        return true;
    }
    let Some(receiver) = written.strip_suffix(".legend") else {
        return false;
    };
    let leaf = receiver.rsplit('.').next().unwrap_or(receiver);
    let base = leaf.split('[').next().unwrap_or(leaf).to_ascii_lowercase();
    base == "ax"
        || base.starts_with("ax")
        || base.ends_with("_ax")
        || base == "subplot"
        || base == "subplots"
}

fn inspect_plotly_legend_placement(
    written: &str,
    resolved: Option<&str>,
    method: &str,
    call: &Node<'_>,
    symbol: &str,
    hidden_legend_receivers: &HashSet<(String, String)>,
) -> Option<String> {
    let layout = if method == "update_layout" {
        let receiver = written.strip_suffix(".update_layout")?;
        if hidden_legend_receivers.contains(&(symbol.to_owned(), receiver.to_owned())) {
            return None;
        }
        call.clone()
    } else if method == "Layout" && resolved.is_some_and(|name| name.starts_with("plotly.")) {
        call.clone()
    } else if method == "Figure" && resolved.is_some_and(|name| name.starts_with("plotly.")) {
        syntax::keyword_arg(call, "layout").filter(|node| {
            node.kind() == "dictionary"
                || node
                    .field("function")
                    .is_some_and(|func| func.text() == "dict")
        })?
    } else {
        return None;
    };
    if py_mapping_value(&layout, "showlegend").is_some_and(|v| v.text().trim() == "False") {
        return None;
    }
    let legend = py_mapping_value(&layout, "legend")?;
    if py_mapping_value(&legend, "visible").is_some_and(|v| v.text().trim() == "False") {
        return None;
    }
    if ["xref", "yref"].iter().any(|key| {
        py_mapping_value(&legend, key)
            .and_then(|v| syntax::string_literal(&v))
            .as_deref()
            == Some("container")
    }) {
        return None;
    }
    let x = parse_number(&py_mapping_value(&legend, "x")?)?;
    let y = parse_number(&py_mapping_value(&legend, "y")?)?;
    let xanchor = py_mapping_value(&legend, "xanchor").and_then(|v| syntax::string_literal(&v));
    let yanchor = py_mapping_value(&legend, "yanchor").and_then(|v| syntax::string_literal(&v));
    legend_inside_plot((x, y), (xanchor.as_deref(), yanchor.as_deref()))
        .then(|| format!("Plotly legend is explicitly positioned inside the plot at ({x}, {y})."))
}

fn is_px_plot_area_call(resolved: Option<&str>) -> bool {
    resolved.is_some_and(|name| {
        name.strip_prefix("plotly.express.").is_some_and(|func| {
            !func.contains('.')
                && !matches!(
                    func,
                    "pie"
                        | "treemap"
                        | "sunburst"
                        | "icicle"
                        | "funnel_area"
                        | "parallel_coordinates"
                        | "parallel_categories"
                        | "get_trendline_results"
                        | "set_mapbox_access_token"
                )
        })
    })
}

fn is_go_plot_area_figure(resolved: Option<&str>, call: &Node<'_>) -> bool {
    let is_fig = resolved.is_some_and(|name| {
        matches!(
            name,
            "plotly.graph_objects.Figure"
                | "plotly.graph_objs.Figure"
                | "plotly.graph_objects.FigureWidget"
                | "plotly.graph_objs.FigureWidget"
                | "plotly.subplots.make_subplots"
        )
    });
    if !is_fig {
        return false;
    }
    if let Some(first) = first_positional_arg(call) {
        let arg_text = first.text();
        if [
            "Table(",
            "Pie(",
            "Treemap(",
            "Sunburst(",
            "Icicle(",
            "Funnelarea(",
            "Parcoords(",
            "Parcats(",
            "Sankey(",
            "Indicator(",
        ]
        .iter()
        .any(|trace| arg_text.contains(trace))
        {
            return false;
        }
    }
    true
}

/// Checks Plotly Python calls for dynamite plots, stacked histograms, log-scale bars,
/// non-equal-area choropleths, and symbol-scoped template, label, and legend gaps.
#[expect(
    clippy::too_many_arguments,
    reason = "internal per-call Plotly AST inspector sharing symbol context"
)]
fn inspect_plotly_call(
    written: &str,
    resolved: Option<&str>,
    method: &str,
    call: &Node<'_>,
    symbol: &str,
    file_ctx: &mut FileContext,
    shown: &str,
    tracked: &str,
    line: usize,
    findings: &mut Vec<Finding>,
) {
    let mut sink = LineFindingSink {
        shown,
        tracked,
        findings,
    };
    inspect_plotly_template_and_labels(
        written, resolved, method, call, symbol, file_ctx, line, &mut sink,
    );
    inspect_plotly_legend_and_marks(
        written, resolved, method, call, symbol, file_ctx, line, &mut sink,
    );
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal helper sharing symbol context and finding sink"
)]
fn inspect_plotly_template_and_labels(
    written: &str,
    resolved: Option<&str>,
    method: &str,
    call: &Node<'_>,
    symbol: &str,
    file_ctx: &mut FileContext,
    line: usize,
    sink: &mut LineFindingSink<'_>,
) {
    let is_px_plot_area = is_px_plot_area_call(resolved);
    if (is_px_plot_area || is_go_plot_area_figure(resolved, call))
        && !file_ctx.has(FILE_PACK_TEMPLATE)
        && !file_ctx.has(FILE_MODULE_TEMPLATE)
        && !file_ctx.has(FILE_STREAMLIT)
        && file_ctx.has(FILE_LOCAL_TEMPLATE)
        && let Some(sym) = file_ctx.symbols.get_mut(symbol)
        && !sym.has(SYM_SETS_TEMPLATE)
        && !sym.has(SYM_REPORTED_PLOTLY_TEMPLATE)
    {
        sym.set(SYM_REPORTED_PLOTLY_TEMPLATE);
        sink.push(
            Kind::DefaultTemplate,
            &format!("plotly-local-default-template\n{symbol}"),
            line,
            format!(
                "`{written}` in `{symbol}` sets no template while another function styles locally, leaving this figure on Plotly's `#E5ECF6` default. Set `pio.templates.default = \"warm_editorial\"` (`xpd find xpd/recipe/plotly-chart`) or help the user pick a fitting non-tinted theme (Warm Editorial, Slate Dark, Soft Grid, or Transparent)."
            ),
            2,
        );
    }
    if matches!(method, "update_layout" | "Layout" | "Figure") {
        for (axis_key, attr) in [("xaxis", "xaxis_title"), ("yaxis", "yaxis_title")] {
            if let Some(title) =
                py_mapping_value(call, attr).and_then(|v| syntax::string_literal(&v))
                && looks_like_identifier(&title)
            {
                sink.push(
                    Kind::ColumnNameLabel,
                    &format!("plotly-explicit-title\n{axis_key}\n{title}"),
                    line,
                    format!(
                        "`{attr}=\"{title}\"` uses a raw code identifier as an axis title. Spell out axis labels in plain words with units."
                    ),
                    2,
                );
            }
            if let Some(axis_map) = py_mapping_value(call, axis_key)
                && let Some(title_node) = py_mapping_value(&axis_map, "title")
                && let Some(title) = syntax::string_literal(&title_node).or_else(|| {
                    py_mapping_value(&title_node, "text").and_then(|v| syntax::string_literal(&v))
                })
                && looks_like_identifier(&title)
            {
                sink.push(
                    Kind::ColumnNameLabel,
                    &format!("plotly-axis-dict-title\n{axis_key}\n{title}"),
                    line,
                    format!(
                        "`{axis_key}.title` `{title}` looks like a raw code identifier. Spell out axis labels in plain words with units."
                    ),
                    2,
                );
            }
        }
    }
    if matches!(method, "update_xaxes" | "update_yaxes")
        && let Some(title) = py_mapping_value(call, "title_text")
            .or_else(|| py_mapping_value(call, "title"))
            .and_then(|v| syntax::string_literal(&v))
        && looks_like_identifier(&title)
    {
        sink.push(
            Kind::ColumnNameLabel,
            &format!("plotly-update-axes-title\n{method}\n{title}"),
            line,
            format!(
                "`{written}` sets axis title to raw identifier `{title}`. Spell out axis labels in plain words with units."
            ),
            2,
        );
    }
    if is_px_plot_area && syntax::keyword_arg(call, "labels").is_none() {
        for (kw, flag) in [("x", SYM_CLEAN_X_TITLE), ("y", SYM_CLEAN_Y_TITLE)] {
            if !file_ctx.sym_has(symbol, flag)
                && let Some(col) =
                    syntax::keyword_arg(call, kw).and_then(|v| syntax::string_literal(&v))
                && looks_like_identifier(&col)
            {
                sink.push(
                    Kind::ColumnNameLabel,
                    &format!("plotly-px-col-label\n{symbol}\n{kw}\n{col}"),
                    line,
                    format!(
                        "`{written}({kw}=\"{col}\")` puts raw column identifier `{col}` on the axis without `labels={{...}}` or a clean title override."
                    ),
                    2,
                );
            }
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal helper sharing symbol context and finding sink"
)]
fn inspect_plotly_legend_and_marks(
    written: &str,
    resolved: Option<&str>,
    method: &str,
    call: &Node<'_>,
    symbol: &str,
    file_ctx: &FileContext,
    line: usize,
    sink: &mut LineFindingSink<'_>,
) {
    if !file_ctx.sym_has(symbol, SYM_HIDES_LEGEND) && !file_ctx.sym_has(symbol, SYM_DIRECT_LABELS) {
        if method == "add_trace"
            && is_inside_loop(call)
            && let Some(first) = first_positional_arg(call)
            && first.kind() == "call"
            && first
                .field("function")
                .is_some_and(|f| f.text().contains("Scatter"))
            && syntax::keyword_arg(&first, "name").is_some()
            && syntax::keyword_arg(&first, "mode")
                .and_then(|v| syntax::string_literal(&v))
                .as_deref()
                != Some("markers")
        {
            sink.push(
                Kind::LegendInsteadOfLabels,
                &format!("plotly-loop-legend\n{symbol}"),
                line,
                format!(
                    "`{written}` adds named traces in a loop without direct labels or `showlegend=False`. Label series directly on the chart."
                ),
                2,
            );
        }
        if resolved
            .is_some_and(|name| matches!(name, "plotly.express.line" | "plotly.express.area"))
            && syntax::keyword_arg(call, "color").is_some()
            && syntax::keyword_arg(call, "line_group").is_none()
        {
            sink.push(
                Kind::LegendInsteadOfLabels,
                &format!("plotly-px-color-legend\n{symbol}\n{method}"),
                line,
                format!(
                    "`{written}(..., color=...)` creates a multi-series legend without direct labels or `showlegend=False`. Label series directly on the chart."
                ),
                2,
            );
        }
        if method == "update_layout"
            && !file_ctx.sym_has(symbol, SYM_BAR_OR_AREA)
            && py_mapping_value(call, "showlegend").is_some_and(|v| v.text().trim() == "True")
        {
            sink.push(
                Kind::LegendInsteadOfLabels,
                &format!("plotly-explicit-showlegend\n{symbol}"),
                line,
                format!(
                    "`{written}(showlegend=True)` relies on a legend with no direct labels in `{symbol}`. Label series directly on the chart and set `showlegend=False`."
                ),
                2,
            );
        }
    }
    if matches!(method, "bar" | "Bar") {
        if syntax::keyword_arg(call, "error_y").is_some()
            || syntax::keyword_arg(call, "error_x").is_some()
        {
            sink.push(
                Kind::DynamitePlot,
                &format!("plotly-dynamite\n{written}"),
                line,
                format!(
                    "`{written}` attaches error bars to bars, hiding distribution skew and outliers."
                ),
                2,
            );
        }
        let log_y = syntax::keyword_arg(call, "log_y").is_some_and(|v| v.text().trim() == "True");
        let log_x = syntax::keyword_arg(call, "log_x").is_some_and(|v| v.text().trim() == "True");
        if log_y || log_x {
            sink.push(
                Kind::LogScaleBars,
                &format!("plotly-log-bars\n{written}"),
                line,
                format!(
                    "`{written}` plots bars on a logarithmic axis, distorting bar lengths. Use dots or points on log scales."
                ),
                3,
            );
        }
    }
    inspect_stacked_histogram(method, written, call, line, "plotly-multi-histogram", sink);
}

/// Checks `histogram(..., color=..., barmode="stack"|"overlay")` calls.
fn inspect_stacked_histogram(
    method: &str,
    written: &str,
    call: &Node<'_>,
    line: usize,
    key_tag: &str,
    sink: &mut LineFindingSink<'_>,
) {
    if method == "histogram"
        && syntax::keyword_arg(call, "color").is_some()
        && syntax::keyword_arg(call, "barmode")
            .and_then(|v| syntax::string_literal(&v))
            .is_some_and(|mode| matches!(mode.as_str(), "stack" | "overlay"))
    {
        sink.push(
            Kind::StackedOrOverlappingHistogram,
            &format!("{key_tag}\n{written}"),
            line,
            format!(
                "`{written}` stacks or overlaps multi-group histograms. Use density curves, mirrored pyramids, or facets."
            ),
            2,
        );
    }
}

/// Checks Matplotlib, Seaborn, and pandas calls for pie, dual-axis, 3D, rainbow, and hatch faults.
fn inspect_mpl_encoding(
    written: &str,
    method: &str,
    call: &Node<'_>,
    shown: &str,
    tracked: &str,
    line: usize,
    findings: &mut Vec<Finding>,
) {
    let mut sink = LineFindingSink {
        shown,
        tracked,
        findings,
    };
    if method == "pie"
        || (method == "plot"
            && syntax::keyword_arg(call, "kind")
                .and_then(|value| syntax::string_literal(&value))
                .as_deref()
                == Some("pie"))
    {
        sink.push(
            Kind::PieChart,
            &format!("mpl-pie\n{written}"),
            line,
            format!("`{written}` draws a pie chart. Replace with a sorted bar chart or a table."),
            3,
        );
    }
    if matches!(method, "twinx" | "twiny") {
        sink.push(
            Kind::DualAxis,
            &format!("mpl-dual-axis\n{written}"),
            line,
            format!(
                "`{written}` adds a second value axis. Use small multiples with shared scales instead."
            ),
            3,
        );
    }
    if syntax::keyword_arg(call, "projection")
        .and_then(|value| syntax::string_literal(&value))
        .is_some_and(|proj| proj.eq_ignore_ascii_case("3d"))
    {
        sink.push(
            Kind::ExtraDimensions,
            &format!("mpl-3d\n{written}"),
            line,
            format!(
                "`{written}` uses a 3D projection. Keep depicted dimensions equal to data dimensions."
            ),
            3,
        );
    }
    if let Some(cmap) = syntax::keyword_arg(call, "cmap").and_then(|v| syntax::string_literal(&v))
        && is_rainbow_scale(&cmap)
    {
        sink.push(
            Kind::RainbowColorscale,
            &format!("mpl-rainbow\n{cmap}"),
            line,
            format!(
                "`cmap=\"{cmap}\"` uses an unordered rainbow palette. Use an ordered lightness scale."
            ),
            2,
        );
    }
    if matches!(method, "bar" | "barh" | "Bar")
        && (syntax::keyword_arg(call, "yerr").is_some()
            || syntax::keyword_arg(call, "xerr").is_some()
            || syntax::keyword_arg(call, "error_y").is_some()
            || syntax::keyword_arg(call, "error_x").is_some())
    {
        sink.push(
            Kind::DynamitePlot,
            &format!("dynamite\n{written}"),
            line,
            format!(
                "`{written}` attaches error bars to bars, hiding distribution skew and outliers. Use point estimates with graded intervals or jittered points."
            ),
            2,
        );
    }
    inspect_stacked_histogram(method, written, call, line, "multi-histogram", &mut sink);
    if let Some(hatch) = syntax::keyword_arg(call, "hatch").and_then(|v| syntax::string_literal(&v))
        && !hatch.is_empty()
    {
        sink.push(
            Kind::PatternFill,
            &format!("mpl-hatch\n{hatch}"),
            line,
            format!(
                "`hatch=\"{hatch}\"` introduces moire vibration. Use flat muted tints or direct labels."
            ),
            2,
        );
    }
}

/// Checks Matplotlib and Seaborn calls for grids, spines, legends, labels, baselines, rotated ticks,
/// all-caps titles, vertical figsize, tiny fonts, and thick lines.
#[expect(
    clippy::too_many_arguments,
    reason = "internal per-call Matplotlib AST inspector sharing symbol context"
)]
fn inspect_mpl_layout(
    written: &str,
    resolved: Option<&str>,
    method: &str,
    call: &Node<'_>,
    symbol: &str,
    file_ctx: &mut FileContext,
    shown: &str,
    tracked: &str,
    line: usize,
    findings: &mut Vec<Finding>,
) {
    let mut sink = LineFindingSink {
        shown,
        tracked,
        findings,
    };
    inspect_mpl_chrome_and_scales(
        written, resolved, method, call, symbol, file_ctx, line, &mut sink,
    );
    inspect_mpl_ticks_and_lines(written, method, call, line, &mut sink);
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal helper sharing symbol context and finding sink"
)]
fn inspect_mpl_chrome_and_scales(
    written: &str,
    resolved: Option<&str>,
    method: &str,
    call: &Node<'_>,
    symbol: &str,
    file_ctx: &mut FileContext,
    line: usize,
    sink: &mut LineFindingSink<'_>,
) {
    if method == "grid" {
        let disabled = first_positional_arg(call).is_some_and(|v| v.text().trim() == "False")
            || syntax::keyword_arg(call, "visible").is_some_and(|v| v.text().trim() == "False");
        let faint_alpha = syntax::keyword_arg(call, "alpha")
            .and_then(|v| parse_number(&v))
            .is_some_and(|a| a <= 0.25);
        let single_axis = syntax::keyword_arg(call, "axis")
            .and_then(|v| syntax::string_literal(&v))
            .is_some_and(|axis| matches!(axis.as_str(), "x" | "y"));
        if !disabled && (!single_axis || !faint_alpha) {
            sink.push(
                Kind::HeavyGrid,
                &format!("mpl-grid\n{written}"),
                line,
                format!(
                    "`{written}` enables a heavy or two-way grid. Remove the grid or restrict it to one faint axis (`axis=\"y\", alpha=0.2`)."
                ),
                2,
            );
        }
    }
    if matches!(method, "set_xlabel" | "set_ylabel" | "xlabel" | "ylabel")
        && let Some(label_node) = first_positional_arg(call)
            .or_else(|| syntax::keyword_arg(call, "xlabel"))
            .or_else(|| syntax::keyword_arg(call, "ylabel"))
        && let Some(label) = syntax::string_literal(&label_node)
        && looks_like_identifier(&label)
    {
        sink.push(
            Kind::ColumnNameLabel,
            &format!("mpl-col-label\n{written}\n{label}"),
            line,
            format!(
                "`{written}(\"{label}\")` uses a raw column identifier as an axis label. Spell out labels in plain words with units."
            ),
            2,
        );
    }
    if method == "legend"
        && is_mpl_axes_legend_call(written, resolved)
        && !file_ctx.sym_has(symbol, SYM_DIRECT_LABELS)
    {
        sink.push(
            Kind::LegendInsteadOfLabels,
            &format!("mpl-legend\n{symbol}"),
            line,
            format!(
                "`{written}` relies on a legend with no direct annotations in `{symbol}`. Label series directly on the axes instead."
            ),
            2,
        );
    }
    if matches!(method, "subplots" | "add_subplot" | "figure")
        && !file_ctx.has(FILE_MPL_DESPINE)
        && let Some(sym) = file_ctx.symbols.get_mut(symbol)
        && sym.has(SYM_MPL_MARK)
        && !sym.has(SYM_REPORTED_MPL_BOX)
    {
        sym.set(SYM_REPORTED_MPL_BOX);
        sink.push(
            Kind::BoxedFrame,
            &format!("mpl-box-frame\n{symbol}"),
            line,
            format!(
                "`{written}` leaves Matplotlib's default four-sided box frame intact. Hide the top and right spines (`ax.spines[['top', 'right']].set_visible(False)` or `sns.despine()`)."
            ),
            1,
        );
    }
    inspect_mpl_bar_scales(written, method, call, symbol, file_ctx, line, sink);
}

fn inspect_mpl_bar_scales(
    written: &str,
    method: &str,
    call: &Node<'_>,
    symbol: &str,
    file_ctx: &FileContext,
    line: usize,
    sink: &mut LineFindingSink<'_>,
) {
    if matches!(method, "set_ylim" | "ylim") && file_ctx.sym_has(symbol, SYM_BAR_OR_AREA) {
        let lo = syntax::keyword_arg(call, "bottom")
            .and_then(|v| parse_number(&v))
            .or_else(|| {
                first_positional_arg(call).and_then(|arg| {
                    parse_number(&arg).or_else(|| parse_number_pair(&arg).map(|(l, _)| l))
                })
            });
        if let Some(low) = lo
            && low > 0.0
        {
            sink.push(
                Kind::NonZeroBaseline,
                &format!("mpl-nonzero-ylim\n{symbol}"),
                line,
                format!(
                    "`{written}` starts bar or area y-axis at {low} instead of zero, distorting bar lengths."
                ),
                3,
            );
        }
    }
    if matches!(method, "set_yscale" | "yscale")
        && file_ctx.sym_has(symbol, SYM_BAR_OR_AREA)
        && first_positional_arg(call)
            .and_then(|v| syntax::string_literal(&v))
            .as_deref()
            == Some("log")
    {
        sink.push(
            Kind::LogScaleBars,
            &format!("mpl-log-bars\n{symbol}"),
            line,
            format!(
                "`{written}(\"log\")` plots bars on a logarithmic axis. Use dots or points on log scales."
            ),
            3,
        );
    }
}

fn inspect_mpl_ticks_and_lines(
    written: &str,
    method: &str,
    call: &Node<'_>,
    line: usize,
    sink: &mut LineFindingSink<'_>,
) {
    if matches!(
        method,
        "tick_params" | "set_xlabel" | "set_ylabel" | "xlabel" | "ylabel" | "xticks" | "yticks"
    ) {
        let size = syntax::keyword_arg(call, "labelsize")
            .or_else(|| syntax::keyword_arg(call, "fontsize"))
            .and_then(|n| parse_number(&n));
        if let Some(pt) = size
            && pt > 0.0
            && pt < 9.0
        {
            sink.push(
                Kind::TinyAxisLabels,
                &format!("mpl-tiny-font\n{written}"),
                line,
                format!(
                    "`{written}` sets label font size to {pt} pt (below 9 pt minimum for legibility)."
                ),
                2,
            );
        }
    }
    if matches!(method, "xticks" | "tick_params" | "set_xticklabels") {
        let angle_node = syntax::keyword_arg(call, "rotation")
            .or_else(|| syntax::keyword_arg(call, "labelrotation"));
        if let Some(angle) = angle_node.and_then(|n| parse_number(&n))
            && angle.abs() > 0.0
            && (angle.abs() % 180.0) > 0.0
        {
            sink.push(
                Kind::RotatedTicks,
                &format!("mpl-rotated-ticks\n{written}"),
                line,
                format!(
                    "`{written}` rotates tick labels by {angle} degrees. Keep words running left to right."
                ),
                2,
            );
        }
    }
    if matches!(method, "set_title" | "suptitle" | "title")
        && let Some(first_arg) = first_positional_arg(call)
        && let Some(title) = syntax::string_literal(&first_arg)
        && is_all_caps(&title)
    {
        sink.push(
            Kind::AllCapsText,
            &format!("mpl-all-caps\n{title}"),
            line,
            format!("Title `{title}` is written in all capitals. Use sentence case."),
            2,
        );
    }
    if matches!(method, "subplots" | "figure")
        && panel_count(call) == 1
        && let Some(figsize) = syntax::keyword_arg(call, "figsize")
        && let Some((width, height)) = parse_number_pair(&figsize)
        && height > width
    {
        sink.push(
            Kind::VerticalAspectRatio,
            &format!("mpl-vertical-figsize\n{written}"),
            line,
            format!(
                "`figsize=({width}, {height})` is taller than wide for a single panel. Default to wider than tall."
            ),
            2,
        );
    }
    if matches!(method, "plot" | "lineplot") {
        let lw = syntax::keyword_arg(call, "linewidth")
            .or_else(|| syntax::keyword_arg(call, "lw"))
            .and_then(|n| parse_number(&n));
        if let Some(width) = lw
            && width >= 4.0
        {
            sink.push(
                Kind::ThickLine,
                &format!("mpl-thick-line\n{written}"),
                line,
                format!(
                    "`linewidth={width}` draws a heavy line. Keep data lines thin and delicate."
                ),
                1,
            );
        }
    }
}

/// Static checks on `go.Table(header=..., cells=...)`.
fn inspect_plotly_table(
    call: &Node<'_>,
    symbol: &str,
    file_ctx: &FileContext,
    shown: &str,
    tracked: &str,
    line: usize,
    findings: &mut Vec<Finding>,
) {
    let mut sink = LineFindingSink {
        shown,
        tracked,
        findings,
    };
    if let Some(header) = syntax::keyword_arg(call, "header")
        && let Some(values) = py_mapping_value(&header, "values")
    {
        inspect_table_headers(
            &py_string_list(&values),
            "go-table-header",
            |raw| {
                format!(
                    "`go.Table` header `{raw}` looks like a raw identifier or all-caps label. Spell out headers in sentence case with units."
                )
            },
            line,
            &mut sink,
        );
        let written = values.text();
        if written.contains(".columns") {
            sink.push(
                Kind::TableRawHeader,
                "go-table-header-columns",
                line,
                format!(
                    "`go.Table` takes its header from the frame's column names as they are (`{written}`). Spell out headers in sentence case with units."
                ),
                2,
            );
        }
    }
    inspect_plotly_table_notes(symbol, file_ctx, line, &mut sink);

    if let Some(cells) = syntax::keyword_arg(call, "cells") {
        inspect_plotly_table_cell_format(&cells, file_ctx.long_decimal.as_deref(), line, &mut sink);
        if let Some(fill) = py_mapping_value(&cells, "fill_color").or_else(|| {
            py_mapping_value(&cells, "fill").and_then(|f| py_mapping_value(&f, "color"))
        }) && has_nested_alternating_colors(&fill)
        {
            sink.push(
                Kind::TableZebraStriping,
                "go-table-zebra",
                line,
                "`go.Table` applies alternating row fill colors. Remove zebra striping and separate topical row groups with thin horizontal rules.",
                2,
            );
        }

        let line_width = py_mapping_value(&cells, "line_width")
            .or_else(|| {
                py_mapping_value(&cells, "line").and_then(|l| py_mapping_value(&l, "width"))
            })
            .and_then(|n| parse_number(&n));
        if let Some(width) = line_width
            && width >= 2.0
        {
            sink.push(
                Kind::TableVerticalRules,
                "go-table-borders",
                line,
                format!(
                    "`go.Table` sets heavy cell borders (`line.width={width}`). Avoid vertical cages and heavy cell boxes."
                ),
                2,
            );
        }
    }
}

/// Static `go.Table` checks on the words around a table: a title in its symbol and a source note
/// in its file.
fn inspect_plotly_table_notes(
    symbol: &str,
    file_ctx: &FileContext,
    line: usize,
    sink: &mut LineFindingSink<'_>,
) {
    if !file_ctx.has(FILE_PAGE_HOST) && !file_ctx.sym_has(symbol, SYM_SETS_TITLE) {
        sink.push(
            Kind::TableMissingTitle,
            &format!("go-table-missing-title\n{symbol}"),
            line,
            format!(
                "`go.Table` in `{symbol}` has no title. State what the table shows, with its units and scope, in `title=\"...\"`."
            ),
            2,
        );
    }
    if !file_ctx.has(FILE_SOURCE_NOTE) {
        sink.push(
            Kind::TableMissingSource,
            "go-table-missing-source",
            line,
            "`go.Table` names no data source, and no text in this file does. Add a source note below the table.",
            2,
        );
    }
}

/// Static `go.Table` checks on how the cells print numbers: plotly centers every cell unless
/// `align` says otherwise, and prints every stored decimal unless `format` says otherwise. The
/// cell values or a frame literal of the file, `long_decimal`, have to hold a number with three
/// or more decimal places for the second check to fire, since the precision of loaded data is
/// unknown.
fn inspect_plotly_table_cell_format(
    cells: &Node<'_>,
    long_decimal: Option<&str>,
    line: usize,
    sink: &mut LineFindingSink<'_>,
) {
    if py_mapping_value(cells, "align").is_none() {
        sink.push(
            Kind::TableNumberAlignment,
            "go-table-default-align",
            line,
            "`go.Table` cells set no `align`, and plotly centers every cell, so the digits of a number column do not line up. Right-align number columns, for example `align=[\"left\", \"right\"]`.",
            2,
        );
    }
    let literal_text = py_mapping_value(cells, "values").is_some_and(|values| {
        values.kind() == "list"
            && values.named_children().all(|column| {
                column.kind() == "list"
                    && column.named_children().all(|cell| cell.kind() == "string")
            })
    });
    let cell_decimal = py_mapping_value(cells, "values").and_then(|values| {
        values
            .dfs()
            .find(is_long_decimal)
            .map(|node| node.text().to_string())
    });
    if py_mapping_value(cells, "format").is_none()
        && !literal_text
        && let Some(number) = cell_decimal.as_deref().or(long_decimal)
    {
        sink.push(
            Kind::TableUnformattedNumbers,
            "go-table-no-format",
            line,
            format!(
                "`go.Table` cells set no `format`, so a number such as `{number}` in this file prints with every stored decimal. Round each number column to the precision the reader needs, for example `format=[None, \",.1f\"]`."
            ),
            2,
        );
    }
}

/// Static checks on `dash_ag_grid.AgGrid(columnDefs=..., dashGridOptions=...)`.
fn inspect_dash_ag_grid(
    call: &Node<'_>,
    shown: &str,
    tracked: &str,
    line: usize,
    findings: &mut Vec<Finding>,
) {
    let mut sink = LineFindingSink {
        shown,
        tracked,
        findings,
    };
    if let Some(col_defs) = syntax::keyword_arg(call, "columnDefs")
        && col_defs.kind() == "list"
    {
        let columns = col_defs
            .named_children()
            .map(|item| AgGridColumn {
                line: item.start_pos().line() + 1,
                field: py_mapping_value(&item, "field").and_then(|n| syntax::string_literal(&n)),
                header: py_mapping_value(&item, "headerName")
                    .and_then(|n| syntax::string_literal(&n)),
                col_type: py_mapping_value(&item, "type").and_then(|n| syntax::string_literal(&n)),
                data_type: py_mapping_value(&item, "cellDataType")
                    .and_then(|n| syntax::string_literal(&n)),
                has_formatter: py_mapping_value(&item, "valueFormatter").is_some(),
                has_right_cell_style: py_mapping_value(&item, "cellStyle")
                    .is_some_and(|style| style.text().contains("right")),
                sort: py_mapping_value(&item, "sort").and_then(|n| syntax::string_literal(&n)),
            })
            .collect();
        inspect_ag_grid_columns(columns, &PYTHON_AG_GRID_DIALECT, &mut sink);
    }
    if let Some(options) = syntax::keyword_arg(call, "dashGridOptions") {
        inspect_ag_grid_options_text(&options.text(), &PYTHON_AG_GRID_DIALECT, line, &mut sink);
    }
}

/// Reads key `name` from a Python dict literal `{"k": v}` or `dict(k=v)` call.
fn py_mapping_value<'t>(node: &Node<'t>, name: &str) -> Option<Node<'t>> {
    if node.kind() == "call" {
        return syntax::keyword_arg(node, name);
    }
    if node.kind() == "dictionary" {
        for pair in node.named_children().filter(|c| c.kind() == "pair") {
            if let Some(key) = pair.field("key").and_then(|k| syntax::string_literal(&k))
                && key == name
            {
                return pair.field("value");
            }
        }
    }
    None
}

/// Extracts all string literals directly inside a Python list or tuple node.
fn py_string_list(node: &Node<'_>) -> Vec<String> {
    if !matches!(node.kind().as_ref(), "list" | "tuple") {
        return Vec::new();
    }
    node.named_children()
        .filter_map(|child| syntax::string_literal(&child))
        .collect()
}

/// Checks whether a Python list literal looks like alternating zebra fill colors (`[["white", "lightgray"]]`).
fn has_nested_alternating_colors(node: &Node<'_>) -> bool {
    if node.kind() != "list" {
        return false;
    }
    let children: Vec<Node<'_>> = node.named_children().collect();
    if children.len() == 1 && children[0].kind() == "list" {
        let inner = py_string_list(&children[0]);
        return inner.len() >= 2 && inner.iter().collect::<BTreeSet<_>>().len() >= 2;
    }
    let direct = py_string_list(node);
    direct.len() >= 2 && direct.iter().collect::<BTreeSet<_>>().len() >= 2
}

/// First positional argument of a Python call node.
fn first_positional_arg<'t>(call: &Node<'t>) -> Option<Node<'t>> {
    call.field("arguments")?
        .named_children()
        .find(|arg| !matches!(arg.kind().as_ref(), "keyword_argument" | "comment"))
}

/// Parses a Python integer or float literal (including unary minus).
fn parse_number(node: &Node<'_>) -> Option<f64> {
    node.text().trim().parse::<f64>().ok()
}

/// Parses a 2-element numeric tuple or list such as `(4, 9)`.
fn parse_number_pair(node: &Node<'_>) -> Option<(f64, f64)> {
    if !matches!(node.kind().as_ref(), "tuple" | "list") {
        return None;
    }
    let nums: Vec<f64> = node
        .named_children()
        .filter_map(|child| parse_number(&child))
        .collect();
    match nums.as_slice() {
        [first, second] => Some((*first, *second)),
        _ => None,
    }
}

fn express_kind(function: &str) -> Option<&'static str> {
    Some(match function {
        "pie" | "sunburst" | "funnel_area" => "pie",
        "bar" | "bar_polar" | "timeline" => "bar",
        "histogram" => "histogram",
        "line" | "line_polar" | "line_3d" | "ecdf" => "line",
        "area" => "area",
        "scatter" | "scatter_3d" | "scatter_polar" | "scatter_matrix" | "strip" => "scatter",
        "box" | "violin" => "box",
        "imshow" | "density_heatmap" | "density_contour" => "heatmap",
        "treemap" | "icicle" => "hierarchy",
        "parallel_coordinates" | "parallel_categories" => "flow",
        "choropleth" | "choropleth_map" | "choropleth_mapbox" | "scatter_geo" | "scatter_map"
        | "scatter_mapbox" | "line_geo" | "line_map" | "line_mapbox" | "density_map"
        | "density_mapbox" => "map",
        _ => return None,
    })
}

/// The kind of a graph objects trace, by its lowercase class name.
fn trace_kind(trace: &str, call: &Node<'_>) -> Option<&'static str> {
    Some(match trace {
        "table" => "table",
        "pie" | "sunburst" | "funnelarea" => "pie",
        "bar" | "barpolar" => "bar",
        "histogram" => "histogram",
        "scatter" | "scattergl" => {
            let mode =
                syntax::keyword_arg(call, "mode").and_then(|mode| syntax::string_literal(&mode));
            match mode {
                Some(mode) if mode.contains("markers") && !mode.contains("lines") => "scatter",
                _ => "line",
            }
        }
        "box" | "violin" => "box",
        "heatmap" | "contour" | "image" | "histogram2d" => "heatmap",
        "treemap" | "icicle" => "hierarchy",
        "sankey" | "parcoords" | "parcats" => "flow",
        "choropleth" | "choroplethmap" | "choroplethmapbox" | "scattergeo" | "scattermap"
        | "scattermapbox" | "densitymap" | "densitymapbox" => "map",
        _ => return None,
    })
}

/// Graph libraries whose node positions a file draws as scatter and line traces.
const GRAPH_LIBRARIES: [&str; 3] = ["networkx", "igraph", "graph_tool"];

/// The kind of a scatter or line trace in a file that imports a graph library: such traces draw
/// the nodes and edges of a network, so they are reviewed as one.
fn graph_layout_kind(kind: &'static str, modules: &BTreeSet<&str>) -> &'static str {
    if matches!(kind, "scatter" | "line") && GRAPH_LIBRARIES.iter().any(|lib| modules.contains(lib))
    {
        "network"
    } else {
        kind
    }
}

fn seaborn_kind(function: &str) -> Option<&'static str> {
    Some(match function {
        "barplot" | "countplot" => "bar",
        "histplot" | "displot" => "histogram",
        "lineplot" | "kdeplot" | "ecdfplot" => "line",
        "scatterplot" | "regplot" | "lmplot" | "stripplot" | "swarmplot" | "jointplot" => "scatter",
        "boxplot" | "violinplot" | "boxenplot" => "box",
        "heatmap" | "clustermap" => "heatmap",
        "catplot" | "relplot" | "pairplot" | "FacetGrid" => "panels",
        _ => return None,
    })
}

fn matplotlib_kind(function: &str, call: &Node<'_>) -> Option<&'static str> {
    Some(match function {
        "pie" => "pie",
        "bar" | "barh" => "bar",
        "hist" => "histogram",
        "plot" | "step" | "stairs" | "errorbar" => "line",
        "fill_between" | "stackplot" => "area",
        "scatter" | "hexbin" => "scatter",
        "boxplot" | "violinplot" => "box",
        "imshow" | "pcolormesh" | "contourf" => "heatmap",
        "subplots" if panel_count(call) > 1 => "panels",
        "subplot_mosaic" => "panels",
        _ => return None,
    })
}

fn panel_count(call: &Node<'_>) -> u64 {
    let number = |node: Option<Node<'_>>| {
        node.filter(|node| node.kind() == "integer")
            .and_then(|node| node.text().parse::<u64>().ok())
    };
    let positional: Vec<Node<'_>> = call
        .field("arguments")
        .map(|list| {
            list.named_children()
                .filter(|argument| !matches!(&*argument.kind(), "keyword_argument" | "comment"))
                .collect()
        })
        .unwrap_or_default();
    let rows =
        number(syntax::keyword_arg(call, "nrows")).or_else(|| number(positional.first().cloned()));
    let cols =
        number(syntax::keyword_arg(call, "ncols")).or_else(|| number(positional.get(1).cloned()));
    rows.unwrap_or(1) * cols.unwrap_or(1)
}

fn pandas_kind(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "line" | "kde" | "density" => "line",
        "bar" | "barh" => "bar",
        "hist" => "histogram",
        "box" => "box",
        "area" => "area",
        "pie" => "pie",
        "scatter" | "hexbin" => "scatter",
        _ => return None,
    })
}
