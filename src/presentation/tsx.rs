//! Static figure detection and Tufte checks on JavaScript, TypeScript, JSX, and TSX ASTs for
//! Plotly (`react-plotly.js`, `plotly.js`) and AG Grid (`ag-grid-react`, `ag-grid-community`).

use std::collections::{BTreeSet, HashMap};

use crate::javascript::{self, JsBindings};
use crate::ledger;
use crate::syntax::{Node, Root};

use super::{
    AgGridColumn, AgGridDialect, Figure, Finding, Kind, LineFindingSink, inspect_ag_grid_columns,
    inspect_ag_grid_options_text, inspect_table_headers, is_all_caps, is_rainbow_scale,
    legend_inside_plot, looks_like_identifier,
};

const TS_AG_GRID_DIALECT: AgGridDialect = AgGridDialect {
    key_prefix: "ts-ag",
    true_token: "true",
    header_evidence: |hdr| {
        format!(
            "AG Grid `headerName: '{hdr}'` is a raw identifier or all-caps label. Spell out headers in sentence case with units."
        )
    },
    field_evidence: |fld| {
        format!(
            "AG Grid column `field: '{fld}'` has no `headerName`. Spell out the column header with units."
        )
    },
    align_hint: "Set `type: 'numericColumn'` or `type: 'rightAligned'`.",
    alpha_order_suffix: "Order rows by content or value.",
    col_border_evidence: "AG Grid enables vertical `columnBorder` lines. Remove vertical gridlines and rely on alignment and horizontal topical dividers.",
    zebra_evidence: "AG Grid sets `oddRowBackgroundColor` zebra striping. Use plain backgrounds with subtle horizontal dividers.",
};

/// What static JS/TS/JSX/TSX inspection extracts from one file.
#[derive(Debug, Default)]
pub(crate) struct TsxSurvey {
    pub(crate) libraries: Vec<&'static str>,
    pub(crate) figures: Vec<Figure>,
    pub(crate) findings: Vec<Finding>,
}

/// Surveys one JS/TS/JSX/TSX file for Plotly and AG Grid figures and static Tufte findings.
pub(crate) fn survey_file(shown: &str, tracked: &str, root: &Root) -> TsxSurvey {
    let bindings = JsBindings::read(&root.root());
    let mut imports = HashMap::new();
    let mut libraries = BTreeSet::new();
    javascript::import_bindings(&root.root(), |source, local, export, call| {
        if !call.is_some_and(|call| bindings.is_local_require(call))
            && let Some(library) = chart_library(source)
        {
            libraries.extend(library.name());
            imports.insert(local.range().start, (library, export.to_owned()));
        }
    });
    let mut state = TsxState {
        shown,
        tracked,
        imports,
        bindings,
        figures: Vec::new(),
        findings: Vec::new(),
        symbol_ordinals: HashMap::new(),
        libraries,
    };
    let factory_components: Vec<_> = state
        .bindings
        .declarations()
        .filter_map(|binding| {
            let value = binding.const_initializer()?;
            let function = unwrap_expr(value).field("function")?;
            let (library, export) = state.imported_member(&function)?;
            (library == ChartLibrary::PlotlyFactory && matches!(export.as_str(), "default" | "*"))
                .then_some(binding.name.range().start)
        })
        .collect();
    state.imports.extend(
        factory_components
            .into_iter()
            .map(|id| (id, (ChartLibrary::ReactPlotly, "default".to_owned()))),
    );

    for node in root.root().dfs() {
        match node.kind().as_ref() {
            "jsx_self_closing_element" | "jsx_opening_element" => state.visit_jsx(&node),
            "call_expression" => state.visit_call(&node),
            _ => {}
        }
    }

    TsxSurvey {
        libraries: state.libraries.into_iter().collect(),
        figures: state.figures,
        findings: state.findings,
    }
}

struct TsxState<'t> {
    shown: &'t str,
    tracked: &'t str,
    imports: HashMap<usize, (ChartLibrary, String)>,
    bindings: JsBindings<'t>,
    figures: Vec<Figure>,
    findings: Vec<Finding>,
    symbol_ordinals: HashMap<(String, &'static str), usize>,
    libraries: BTreeSet<&'static str>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChartLibrary {
    Plotly,
    ReactPlotly,
    PlotlyFactory,
    AgGrid,
    ReactGrid,
    React,
}

impl ChartLibrary {
    fn name(self) -> Option<&'static str> {
        match self {
            Self::Plotly | Self::ReactPlotly | Self::PlotlyFactory => Some("plotly"),
            Self::AgGrid | Self::ReactGrid => Some("ag-grid"),
            Self::React => None,
        }
    }
}

fn chart_library(source: &str) -> Option<ChartLibrary> {
    if matches!(
        source,
        "react-plotly.js/factory" | "react-plotly.js/factory.js"
    ) {
        return Some(ChartLibrary::PlotlyFactory);
    }
    let package = source.split('/').next()?;
    match package {
        "react" => Some(ChartLibrary::React),
        "react-plotly.js" => Some(ChartLibrary::ReactPlotly),
        "ag-grid-react" => Some(ChartLibrary::ReactGrid),
        "plotly" => Some(ChartLibrary::Plotly),
        _ if package.starts_with("plotly.js") => Some(ChartLibrary::Plotly),
        _ if source == "@ag-grid-community/react" => Some(ChartLibrary::ReactGrid),
        _ if package.starts_with("ag-grid-") || package == "@ag-grid-community" => {
            Some(ChartLibrary::AgGrid)
        }
        _ => None,
    }
}

impl<'t> TsxState<'t> {
    fn imported_member(&self, node: &Node<'t>) -> Option<(ChartLibrary, String)> {
        if let (Some(object), Some(member)) = (node.field("object"), node.field("property")) {
            let library = self.module_namespace(&object)?;
            return Some((library, member.text().into_owned()));
        }
        if let Some((library, export)) = self.import_binding(node) {
            return Some((*library, export.clone()));
        }
        let source = javascript::module_call_source(node, &self.bindings)?;
        Some((chart_library(&source)?, "*".to_owned()))
    }

    fn module_namespace(&self, node: &Node<'t>) -> Option<ChartLibrary> {
        if let Some((library, export)) = self.import_binding(node) {
            return matches!(export.as_str(), "*" | "default").then_some(*library);
        }
        let source = javascript::module_call_source(node, &self.bindings)?;
        chart_library(&source)
    }

    fn import_binding(&self, node: &Node<'t>) -> Option<&(ChartLibrary, String)> {
        let mut reference = node.clone();
        loop {
            let binding = self.bindings.lookup(&reference)?;
            if let Some(import) = self.imports.get(&binding.name.range().start) {
                return Some(import);
            }
            let alias = unwrap_expr(binding.const_initializer()?);
            if alias.kind() != "identifier" || alias.range().start >= reference.range().start {
                return None;
            }
            reference = alias;
        }
    }

    fn visit_jsx(&mut self, node: &Node<'t>) {
        if let Some(name) = node.field("name") {
            self.visit_component(node, &name, &format!("<{}>", name.text()), |key| {
                jsx_attr_expr(node, key)
            });
        }
    }

    fn visit_component(
        &mut self,
        node: &Node<'t>,
        component: &Node<'t>,
        call: &str,
        prop: impl Fn(&str) -> Option<Node<'t>>,
    ) {
        let Some((library, export)) = self.imported_member(component) else {
            return;
        };
        match (library, export.as_str()) {
            (ChartLibrary::ReactPlotly, "default" | "*" | "Plot") => {
                let data = prop("data").map(|expr| resolve_binding(expr, &self.bindings));
                let layout = prop("layout").map(|expr| resolve_binding(expr, &self.bindings));
                self.record_plotly(node, call, data.as_ref(), layout.as_ref());
            }
            (ChartLibrary::ReactGrid, "default" | "AgGridReact") => {
                let columns = prop("columnDefs").map(|expr| resolve_binding(expr, &self.bindings));
                let options = prop("gridOptions").map(|expr| resolve_binding(expr, &self.bindings));
                let theme = prop("theme").map(|expr| resolve_binding(expr, &self.bindings));
                self.record_grid(
                    node,
                    call,
                    columns.as_ref(),
                    options.as_ref(),
                    theme.as_ref(),
                );
            }
            _ => {}
        }
    }

    fn visit_call(&mut self, node: &Node<'t>) {
        let Some(func) = node.field("function") else {
            return;
        };
        let written = func.text();
        if let Some((library, export)) = self.imported_member(&func) {
            match (library, export.as_str()) {
                (ChartLibrary::Plotly, "newPlot" | "react") => {
                    let mut args = javascript::call_arguments(node).skip(1);
                    let spec = args.next().map(|arg| resolve_binding(arg, &self.bindings));
                    let (data, layout) = match spec {
                        Some(ref spec) if spec.kind() == "object" => (
                            js_object_prop(spec, "data")
                                .map(|arg| resolve_binding(arg, &self.bindings)),
                            js_object_prop(spec, "layout")
                                .map(|arg| resolve_binding(arg, &self.bindings)),
                        ),
                        _ => (
                            spec,
                            args.next().map(|arg| resolve_binding(arg, &self.bindings)),
                        ),
                    };
                    self.record_plotly(node, &written, data.as_ref(), layout.as_ref());
                    return;
                }
                (ChartLibrary::AgGrid, "createGrid") => {
                    let options = javascript::call_arguments(node)
                        .nth(1)
                        .map(|arg| resolve_binding(arg, &self.bindings));
                    let prop = |key| {
                        options
                            .as_ref()
                            .and_then(|obj| js_object_prop(obj, key))
                            .map(|arg| resolve_binding(arg, &self.bindings))
                    };
                    let columns = prop("columnDefs");
                    let theme = prop("theme");
                    self.record_grid(
                        node,
                        &written,
                        columns.as_ref(),
                        options.as_ref(),
                        theme.as_ref(),
                    );
                    return;
                }
                (ChartLibrary::React, "createElement") => {
                    let mut args = javascript::call_arguments(node);
                    if let Some(component) = args.next() {
                        let props = args.next().map(|arg| resolve_binding(arg, &self.bindings));
                        self.visit_component(node, &component, &written, |key| {
                            props.as_ref().and_then(|obj| js_object_prop(obj, key))
                        });
                    }
                    return;
                }
                _ => {}
            }
        }
        if func
            .field("property")
            .is_some_and(|name| name.text() == "withParams")
            && let Some(theme) = func.field("object")
            && matches!(
                self.imported_member(&theme),
                Some((ChartLibrary::AgGrid, _))
            )
            && let Some(params) = javascript::call_arguments(node).next()
        {
            let mut sink = LineFindingSink {
                shown: self.shown,
                tracked: self.tracked,
                findings: &mut self.findings,
            };
            inspect_ag_grid_options_text(
                &params.text(),
                &TS_AG_GRID_DIALECT,
                node.start_pos().line() + 1,
                &mut sink,
            );
        }
    }

    fn record_plotly(
        &mut self,
        node: &Node<'t>,
        call: &str,
        data: Option<&Node<'t>>,
        layout: Option<&Node<'t>>,
    ) {
        for kind in plotly_data_kinds(data) {
            self.add_figure(node, call, kind, "plotly");
        }
        inspect_plotly_spec(
            data,
            layout,
            self.shown,
            self.tracked,
            node.start_pos().line() + 1,
            &mut self.findings,
        );
    }

    fn record_grid(
        &mut self,
        node: &Node<'t>,
        call: &str,
        columns: Option<&Node<'t>>,
        options: Option<&Node<'t>>,
        theme: Option<&Node<'t>>,
    ) {
        self.add_figure(node, call, "table", "ag-grid");
        inspect_ag_grid_props(
            columns,
            options,
            theme,
            self.shown,
            self.tracked,
            node.start_pos().line() + 1,
            &mut self.findings,
        );
    }

    fn add_figure(
        &mut self,
        node: &Node<'t>,
        call: &str,
        kind: &'static str,
        library: &'static str,
    ) {
        let symbol = enclosing_symbol(node);
        let nth = self
            .symbol_ordinals
            .entry((symbol.clone(), kind))
            .or_default();
        *nth += 1;
        let key = format!("{}\n{symbol}\n{kind}", self.tracked);
        self.libraries.insert(library);
        self.figures.push(Figure {
            id: ledger::finding_id("figure", &key, *nth),
            file: self.shown.to_owned(),
            tracked: self.tracked.to_owned(),
            line: node.start_pos().line() + 1,
            symbol,
            call: call.to_owned(),
            kind,
            library,
            route: javascript_chart_route(kind, library),
        });
    }
}

fn javascript_chart_route(kind: &str, library: &str) -> &'static str {
    match (kind, library) {
        ("table", "ag-grid") => "AG Grid columnDefs and rowData",
        ("table", _) => "Plotly table trace",
        ("pie", _) => "Plotly bar trace sorted by value, or a table",
        ("bar", _) => "Plotly bar trace",
        ("histogram", _) => "Plotly histogram trace",
        ("line", _) => "Plotly scatter trace with mode: lines",
        ("scatter", _) => "Plotly scatter trace with mode: markers",
        ("box", _) => "Plotly box trace",
        ("heatmap", _) => "Plotly heatmap trace",
        ("hierarchy", _) => "Plotly treemap or icicle trace",
        ("flow", _) => "Plotly sankey or parallel coordinates trace",
        ("map", _) => "Plotly choropleth or scattermap trace",
        _ => "Plotly trace",
    }
}

/// Unwraps TypeScript `as` / `satisfies` / parenthesized expressions and resolves simple
/// chains of same-file identifier bindings.
fn resolve_binding<'t>(node: Node<'t>, bindings: &JsBindings<'t>) -> Node<'t> {
    let mut value = unwrap_expr(node);
    while matches!(
        value.kind().as_ref(),
        "identifier" | "shorthand_property_identifier"
    ) {
        let Some(binding) = bindings.lookup(&value) else {
            break;
        };
        let Some(target) = binding.const_initializer() else {
            break;
        };
        if target.range().start >= value.range().start {
            break;
        }
        value = unwrap_expr(target);
    }
    value
}

fn unwrap_expr(mut node: Node<'_>) -> Node<'_> {
    loop {
        match node.kind().as_ref() {
            "parenthesized_expression"
            | "as_expression"
            | "satisfies_expression"
            | "type_assertion"
            | "non_null_expression"
            | "jsx_expression" => {
                let next = node
                    .named_children()
                    .find(|child| !matches!(child.kind().as_ref(), "comment" | "type_arguments"));
                if let Some(inner) = next {
                    node = inner;
                    continue;
                }
                return node;
            }
            _ => return node,
        }
    }
}

/// Nearest enclosing TS/JS component, function, method, or class name.
fn enclosing_symbol(node: &Node<'_>) -> String {
    let mut current = node.parent();
    while let Some(parent) = current {
        match parent.kind().as_ref() {
            "function_declaration" | "class_declaration" | "method_definition" => {
                if let Some(name) = parent.field("name") {
                    return name.text().to_string();
                }
            }
            "variable_declarator" => {
                if let Some(name) = parent.field("name")
                    && name.kind() == "identifier"
                {
                    return name.text().to_string();
                }
            }
            _ => {}
        }
        current = parent.parent();
    }
    "<module>".to_owned()
}

/// Extracts the expression inside a JSX attribute `name={expr}` or `name="str"`.
fn jsx_attr_expr<'t>(element: &Node<'t>, attr_name: &str) -> Option<Node<'t>> {
    for child in element.named_children() {
        if child.kind() != "jsx_attribute" {
            continue;
        }
        let mut parts = child.named_children();
        let Some(name) = parts.next() else {
            continue;
        };
        if name.text() != attr_name {
            continue;
        }
        if let Some(value) = parts.next() {
            return Some(unwrap_expr(value));
        }
    }
    None
}

/// Extracts property `key` from a JS/TS `object` literal.
fn js_object_prop<'t>(obj: &Node<'t>, key: &str) -> Option<Node<'t>> {
    if obj.kind() != "object" {
        return None;
    }
    for prop in obj.named_children() {
        if prop.kind() == "shorthand_property_identifier" && prop.text() == key {
            return Some(prop);
        }
        if prop.kind() != "pair" {
            continue;
        }
        let Some(k) = prop.field("key") else {
            continue;
        };
        let key_text = javascript::string_literal(&k).unwrap_or_else(|| k.text().to_string());
        if key_text == key {
            return prop.field("value").map(unwrap_expr);
        }
    }
    None
}

fn js_number(node: &Node<'_>) -> Option<f64> {
    node.text().trim().parse::<f64>().ok()
}

fn js_string_array(node: &Node<'_>) -> Vec<String> {
    if node.kind() != "array" {
        return Vec::new();
    }
    node.named_children()
        .filter_map(|child| javascript::string_literal(&unwrap_expr(child)))
        .collect()
}

/// Classifies Plotly trace kinds from a JS/TS `data` array expression.
fn plotly_data_kinds(data: Option<&Node<'_>>) -> Vec<&'static str> {
    let mut kinds = BTreeSet::new();
    if let Some(array) = data.filter(|node| node.kind() == "array") {
        for trace in array.named_children() {
            let trace = unwrap_expr(trace);
            if trace.kind() != "object" {
                continue;
            }
            let kind = js_object_prop(&trace, "type")
                .and_then(|v| javascript::string_literal(&v))
                .map(|t| t.to_ascii_lowercase());
            let mapped = match kind.as_deref() {
                Some("table") => "table",
                Some("pie" | "sunburst" | "funnelarea") => "pie",
                Some("bar" | "barpolar") => "bar",
                Some("histogram") => "histogram",
                Some("box" | "violin") => "box",
                Some("heatmap" | "contour" | "image" | "histogram2d") => "heatmap",
                Some("treemap" | "icicle") => "hierarchy",
                Some("sankey" | "parcoords" | "parcats") => "flow",
                Some(
                    "choropleth" | "choroplethmap" | "choroplethmapbox" | "scattergeo"
                    | "scattermap" | "scattermapbox" | "densitymap" | "densitymapbox",
                ) => "map",
                _ => {
                    let mode =
                        js_object_prop(&trace, "mode").and_then(|v| javascript::string_literal(&v));
                    if mode
                        .as_deref()
                        .is_some_and(|m| m.contains("markers") && !m.contains("lines"))
                    {
                        "scatter"
                    } else {
                        "line"
                    }
                }
            };
            kinds.insert(mapped);
        }
    }
    if kinds.is_empty() {
        vec!["unknown"]
    } else {
        kinds.into_iter().collect()
    }
}

const TRACE_DIRECT_TEXT: u8 = 1 << 0;
const TRACE_PLOT_AREA: u8 = 1 << 1;
const TRACE_BAR_OR_AREA: u8 = 1 << 2;
const TRACE_VBAR: u8 = 1 << 3;
const TRACE_HBAR: u8 = 1 << 4;

/// Summary of trace properties extracted from a JS/TS Plotly `data` array literal.
#[derive(Default)]
struct TraceSummary {
    trace_count: usize,
    histogram_count: usize,
    flags: u8,
}

impl TraceSummary {
    fn has(&self, flag: u8) -> bool {
        (self.flags & flag) != 0
    }

    fn set(&mut self, flag: u8) {
        self.flags |= flag;
    }
}

/// Static Tufte checks on JS/TS Plotly `data` and `layout` expressions.
fn inspect_plotly_spec(
    data: Option<&Node<'_>>,
    layout: Option<&Node<'_>>,
    shown: &str,
    tracked: &str,
    line: usize,
    findings: &mut Vec<Finding>,
) {
    let traces = data.map_or_else(TraceSummary::default, |node| {
        inspect_plotly_traces(node, shown, tracked, findings)
    });
    if let Some(layout_obj) = layout.filter(|node| node.kind() == "object") {
        inspect_plotly_layout(layout_obj, &traces, shown, tracked, line, findings);
    } else if traces.has(TRACE_PLOT_AREA) {
        let mut sink = LineFindingSink {
            shown,
            tracked,
            findings,
        };
        sink.push(
            Kind::DefaultTemplate,
            "ts-plotly-default-template",
            line,
            "Plotly chart sets no `layout.template` or `plot_bgcolor`, leaving Plotly's `#E5ECF6` default background and grid. Default to Warm Editorial (`xpd find xpd/recipe/plotly-chart`), or help the user pick or tailor a non-tinted theme (Warm Editorial, Slate Dark, Soft Grid, or Transparent).",
            2,
        );
        if (2..=6).contains(&traces.trace_count) && !traces.has(TRACE_DIRECT_TEXT) {
            sink.push(
                Kind::LegendInsteadOfLabels,
                "ts-plotly-legend",
                line,
                "Multi-series Plotly chart relies on a default legend with no direct labels. Label series directly and set `showlegend: false`.",
                2,
            );
        }
    }
}

/// Inspects a JS/TS Plotly `data` array expression, returning trace summary metadata.
fn inspect_plotly_traces(
    data: &Node<'_>,
    shown: &str,
    tracked: &str,
    findings: &mut Vec<Finding>,
) -> TraceSummary {
    if data.kind() != "array" {
        return TraceSummary::default();
    }
    let mut summary = TraceSummary::default();
    for trace in data.named_children() {
        let trace = unwrap_expr(trace);
        if trace.kind() != "object" {
            continue;
        }
        summary.trace_count += 1;
        let trace_line = trace.start_pos().line() + 1;
        let trace_type = js_object_prop(&trace, "type")
            .and_then(|v| javascript::string_literal(&v))
            .map_or_else(|| "scatter".to_owned(), |s| s.to_ascii_lowercase());
        let mode = js_object_prop(&trace, "mode")
            .and_then(|v| javascript::string_literal(&v))
            .unwrap_or_default();

        if mode.contains("text")
            || js_object_prop(&trace, "texttemplate").is_some()
            || (trace_type == "bar" && js_object_prop(&trace, "text").is_some())
        {
            summary.set(TRACE_DIRECT_TEXT);
        }
        if !matches!(
            trace_type.as_str(),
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
            summary.set(TRACE_PLOT_AREA);
        }
        if matches!(trace_type.as_str(), "bar" | "histogram")
            || js_object_prop(&trace, "fill")
                .and_then(|v| javascript::string_literal(&v))
                .is_some_and(|f| f != "none")
        {
            summary.set(TRACE_BAR_OR_AREA);
        }
        if trace_type == "bar" {
            if js_object_prop(&trace, "orientation")
                .and_then(|v| javascript::string_literal(&v))
                .as_deref()
                == Some("h")
            {
                summary.set(TRACE_HBAR);
            } else {
                summary.set(TRACE_VBAR);
            }
        }
        if trace_type == "histogram" {
            summary.histogram_count += 1;
        }
        inspect_plotly_trace_fields(
            &trace,
            &trace_type,
            &mode,
            shown,
            tracked,
            trace_line,
            findings,
        );
    }
    summary
}

/// Checks one JS/TS Plotly trace object literal for Tufte violations.
fn inspect_plotly_trace_fields(
    trace: &Node<'_>,
    trace_type: &str,
    mode: &str,
    shown: &str,
    tracked: &str,
    trace_line: usize,
    findings: &mut Vec<Finding>,
) {
    let mut sink = LineFindingSink {
        shown,
        tracked,
        findings,
    };
    if matches!(trace_type, "pie" | "sunburst" | "funnelarea") {
        sink.push(
            Kind::PieChart,
            &format!("ts-plotly-pie\n{trace_type}"),
            trace_line,
            format!(
                "Plotly trace `type: '{trace_type}'` compares angles instead of a common scale. Use a sorted bar chart or a table."
            ),
            3,
        );
    }
    if trace_type == "indicator" && mode.contains("gauge") {
        sink.push(
            Kind::DecorativeGauge,
            "ts-plotly-gauge",
            trace_line,
            "Plotly gauge indicator uses heavy non-data chrome for a single value. Show a number, text-table, or sparkline.",
            3,
        );
    }
    if matches!(trace_type, "scatter3d" | "surface" | "mesh3d" | "bar3d") {
        sink.push(
            Kind::ExtraDimensions,
            &format!("ts-plotly-3d\n{trace_type}"),
            trace_line,
            format!(
                "Plotly trace `type: '{trace_type}'` depicts extra 3D dimensions. Use a 2D plot or small multiples."
            ),
            3,
        );
    }
    if js_object_prop(trace, "yaxis")
        .and_then(|v| javascript::string_literal(&v))
        .is_some_and(|y| y == "y2")
    {
        sink.push(
            Kind::DualAxis,
            "ts-plotly-dual-y",
            trace_line,
            "Plotly trace assigns `yaxis: 'y2'` creating a dual y-axis. Use small multiples with aligned x-axes.",
            3,
        );
    }
    if let Some(scale) =
        js_object_prop(trace, "colorscale").and_then(|v| javascript::string_literal(&v))
        && is_rainbow_scale(&scale)
    {
        sink.push(
            Kind::RainbowColorscale,
            &format!("ts-plotly-rainbow\n{scale}"),
            trace_line,
            format!(
                "Plotly `colorscale: '{scale}'` has no natural lightness order. Use an ordered sequential scale."
            ),
            2,
        );
    }
    if trace_type == "bar"
        && (js_object_prop(trace, "error_y").is_some()
            || js_object_prop(trace, "error_x").is_some())
    {
        sink.push(
            Kind::DynamitePlot,
            "ts-plotly-dynamite",
            trace_line,
            "Plotly bar trace attaches error bars, hiding distribution skew and outliers.",
            2,
        );
    }
    inspect_plotly_trace_style(trace, trace_line, &mut sink);
    if trace_type == "table" {
        inspect_js_plotly_table(trace, trace_line, &mut sink);
    }
}

/// Checks `line` and `marker` style sub-objects on a JS/TS Plotly trace literal.
fn inspect_plotly_trace_style(trace: &Node<'_>, trace_line: usize, sink: &mut LineFindingSink<'_>) {
    if let Some(line_obj) = js_object_prop(trace, "line") {
        if js_object_prop(&line_obj, "shape")
            .and_then(|v| javascript::string_literal(&v))
            .as_deref()
            == Some("spline")
        {
            sink.push(
                Kind::SmoothedData,
                "ts-plotly-spline",
                trace_line,
                "Plotly `line.shape: 'spline'` invents curvature between observations. Connect points linearly.",
                2,
            );
        }
        if let Some(width) = js_object_prop(&line_obj, "width").and_then(|v| js_number(&v))
            && width >= 4.0
        {
            sink.push(
                Kind::ThickLine,
                "ts-plotly-thick-line",
                trace_line,
                format!(
                    "Plotly `line.width: {width}` draws a heavy stroke. Keep data lines thin (1 to 2 px)."
                ),
                1,
            );
        }
    }
    if let Some(marker_obj) = js_object_prop(trace, "marker") {
        if js_object_prop(&marker_obj, "sizemode")
            .and_then(|v| javascript::string_literal(&v))
            .as_deref()
            == Some("diameter")
        {
            sink.push(
                Kind::DistortedSize,
                "ts-plotly-diameter",
                trace_line,
                "Plotly `marker.sizemode: 'diameter'` squares area relative to value. Use `sizemode: 'area'`.",
                3,
            );
        }
        if js_object_prop(&marker_obj, "pattern").is_some() {
            sink.push(
                Kind::PatternFill,
                "ts-plotly-pattern",
                trace_line,
                "Plotly `marker.pattern` introduces moire vibration. Use flat muted colors or direct labels.",
                2,
            );
        }
    }
}

/// Checks a JS/TS Plotly `layout` object literal for Tufte violations.
fn inspect_plotly_layout(
    layout_obj: &Node<'_>,
    traces: &TraceSummary,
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
    if traces.has(TRACE_PLOT_AREA) {
        let template_prop = js_object_prop(layout_obj, "template");
        let bg_prop = js_object_prop(layout_obj, "plot_bgcolor");
        let stock_template = template_prop
            .as_ref()
            .and_then(javascript::string_literal)
            .is_some_and(|name| matches!(name.as_str(), "plotly" | "ggplot2" | "seaborn"));
        if stock_template || (template_prop.is_none() && bg_prop.is_none()) {
            sink.push(
                Kind::DefaultTemplate,
                "ts-plotly-default-template",
                line,
                "Plotly layout leaves Plotly's default tinted background and grid. Default to Warm Editorial (`xpd find xpd/recipe/plotly-chart`), or help the user pick or tailor a non-tinted theme (Warm Editorial, Slate Dark, Soft Grid, or Transparent).",
                2,
            );
        }
    }
    if js_object_prop(layout_obj, "yaxis2").is_some() {
        sink.push(
            Kind::DualAxis,
            "ts-plotly-layout-yaxis2",
            line,
            "Plotly layout defines `yaxis2` creating a second vertical scale. Prefer small multiples.",
            3,
        );
    }
    if let Some(title_node) = js_object_prop(layout_obj, "title") {
        let title_text = javascript::string_literal(&title_node).or_else(|| {
            js_object_prop(&title_node, "text").and_then(|v| javascript::string_literal(&v))
        });
        if let Some(title) = title_text
            && is_all_caps(&title)
        {
            sink.push(
                Kind::AllCapsText,
                &format!("ts-plotly-caps\n{title}"),
                line,
                format!("Plotly title `{title}` is written in all capitals. Use sentence case."),
                2,
            );
        }
    }
    for axis_key in ["xaxis", "yaxis"] {
        if let Some(axis_obj) = js_object_prop(layout_obj, axis_key) {
            inspect_plotly_axis(&axis_obj, axis_key, traces, line, &mut sink);
        }
    }
    if let (Some(w), Some(h)) = (
        js_object_prop(layout_obj, "width").and_then(|v| js_number(&v)),
        js_object_prop(layout_obj, "height").and_then(|v| js_number(&v)),
    ) && h > w
    {
        sink.push(
            Kind::VerticalAspectRatio,
            "ts-plotly-aspect",
            line,
            format!(
                "Plotly layout `{w}x{h}` is taller than wide. Prefer a horizontal aspect ratio."
            ),
            2,
        );
    }
    if let Some(geo_obj) = js_object_prop(layout_obj, "geo")
        && let Some(proj_obj) = js_object_prop(&geo_obj, "projection")
        && let Some(proj) =
            js_object_prop(&proj_obj, "type").and_then(|v| javascript::string_literal(&v))
        && matches!(proj.as_str(), "mercator" | "equirectangular")
    {
        sink.push(
            Kind::NonEqualAreaChoropleth,
            &format!("ts-plotly-non-equal-area\n{proj}"),
            line,
            format!(
                "Plotly geo layout uses `{proj}` projection. Use an equal-area projection such as `natural earth` or `albers usa`."
            ),
            3,
        );
    }
    inspect_plotly_legend_and_histograms(layout_obj, traces, line, &mut sink);
}

fn inspect_plotly_legend_and_histograms(
    layout_obj: &Node<'_>,
    traces: &TraceSummary,
    line: usize,
    sink: &mut LineFindingSink<'_>,
) {
    if traces.histogram_count >= 2 {
        let barmode =
            js_object_prop(layout_obj, "barmode").and_then(|v| javascript::string_literal(&v));
        if barmode
            .as_deref()
            .is_none_or(|m| matches!(m, "stack" | "overlay"))
        {
            sink.push(
                Kind::StackedOrOverlappingHistogram,
                "ts-plotly-multi-histogram",
                line,
                "Multi-group Plotly histograms stack or overlap bars. Use density curves, mirrored pyramids, or small multiples.",
                2,
            );
        }
    }
    let hides_legend =
        js_object_prop(layout_obj, "showlegend").is_some_and(|v| v.text().trim() == "false");
    let has_data_annotations = js_object_prop(layout_obj, "annotations")
        .filter(|node| node.kind() == "array")
        .is_some_and(|arr| {
            arr.named_children().any(|item| {
                let obj = unwrap_expr(item);
                let xref = js_object_prop(&obj, "xref")
                    .and_then(|v| javascript::string_literal(&v))
                    .unwrap_or_else(|| "x".to_owned());
                let yref = js_object_prop(&obj, "yref")
                    .and_then(|v| javascript::string_literal(&v))
                    .unwrap_or_else(|| "y".to_owned());
                !(xref == "paper" && yref == "paper")
            })
        });
    if (2..=6).contains(&traces.trace_count)
        && !traces.has(TRACE_DIRECT_TEXT)
        && !has_data_annotations
        && !hides_legend
    {
        sink.push(
            Kind::LegendInsteadOfLabels,
            "ts-plotly-legend",
            line,
            "Multi-series Plotly chart relies on a legend with no direct labels. Label series directly and set `showlegend: false`.",
            2,
        );
    }
    if !hides_legend
        && let Some(legend) = js_object_prop(layout_obj, "legend")
        && legend.kind() == "object"
        && js_object_prop(&legend, "visible").is_none_or(|v| v.text().trim() != "false")
        && !["xref", "yref"].iter().any(|key| {
            js_object_prop(&legend, key)
                .and_then(|v| javascript::string_literal(&v))
                .as_deref()
                == Some("container")
        })
        && let (Some(x), Some(y)) = (
            js_object_prop(&legend, "x").and_then(|v| js_number(&v)),
            js_object_prop(&legend, "y").and_then(|v| js_number(&v)),
        )
    {
        let xanchor =
            js_object_prop(&legend, "xanchor").and_then(|v| javascript::string_literal(&v));
        let yanchor =
            js_object_prop(&legend, "yanchor").and_then(|v| javascript::string_literal(&v));
        if legend_inside_plot((x, y), (xanchor.as_deref(), yanchor.as_deref())) {
            sink.push(
                Kind::LegendInsidePlot,
                "ts-plotly-legend-inside",
                line,
                format!("Plotly legend is positioned inside the plot at ({x}, {y})."),
                2,
            );
        }
    }
}

/// Checks one `xaxis` or `yaxis` object in a JS/TS Plotly layout.
fn inspect_plotly_axis(
    axis_obj: &Node<'_>,
    axis_key: &str,
    traces: &TraceSummary,
    line: usize,
    sink: &mut LineFindingSink<'_>,
) {
    inspect_plotly_axis_title_and_scale(axis_obj, axis_key, traces, line, sink);
    if let Some(angle) = js_object_prop(axis_obj, "tickangle").and_then(|v| js_number(&v))
        && angle.abs() > 0.0
        && (angle.abs() % 180.0) > 0.0
    {
        sink.push(
            Kind::RotatedTicks,
            &format!("ts-plotly-tickangle\n{axis_key}"),
            line,
            format!(
                "Plotly `{axis_key}.tickangle: {angle}` rotates labels. Keep words horizontal."
            ),
            2,
        );
    }
    if js_object_prop(axis_obj, "showgrid").is_some_and(|v| v.text().trim() == "true") {
        sink.push(
            Kind::HeavyGrid,
            &format!("ts-plotly-grid\n{axis_key}"),
            line,
            format!(
                "Plotly `{axis_key}.showgrid: true` draws an explicit grid. Erase the grid or mute it faintly."
            ),
            1,
        );
    }
    if let Some(tickfont) = js_object_prop(axis_obj, "tickfont")
        && let Some(size) = js_object_prop(&tickfont, "size").and_then(|v| js_number(&v))
        && size > 0.0
        && size < 9.0
    {
        sink.push(
            Kind::TinyAxisLabels,
            &format!("ts-plotly-tiny-font\n{axis_key}"),
            line,
            format!(
                "Plotly `{axis_key}.tickfont.size: {size}` is below 9 px and illegible when scaled down."
            ),
            2,
        );
    }
    if js_object_prop(axis_obj, "mirror")
        .and_then(|v| javascript::string_literal(&v))
        .is_some_and(|m| m == "true" || m == "all" || m == "ticks")
        || js_object_prop(axis_obj, "mirror").is_some_and(|v| v.text().trim() == "true")
    {
        sink.push(
            Kind::BoxedFrame,
            &format!("ts-plotly-mirror\n{axis_key}"),
            line,
            format!("Plotly `{axis_key}.mirror` encloses the chart in a non-data box frame."),
            1,
        );
    }
}

fn inspect_plotly_axis_title_and_scale(
    axis_obj: &Node<'_>,
    axis_key: &str,
    traces: &TraceSummary,
    line: usize,
    sink: &mut LineFindingSink<'_>,
) {
    if let Some(title_node) = js_object_prop(axis_obj, "title") {
        let title_text = javascript::string_literal(&title_node).or_else(|| {
            js_object_prop(&title_node, "text").and_then(|v| javascript::string_literal(&v))
        });
        if let Some(title) = title_text
            && looks_like_identifier(&title)
        {
            sink.push(
                Kind::ColumnNameLabel,
                &format!("ts-plotly-col-label\n{axis_key}\n{title}"),
                line,
                format!(
                    "Plotly `{axis_key}.title` `{title}` looks like a raw code identifier. Spell out axis labels in plain words with units."
                ),
                2,
            );
        }
    }
    if axis_key == "yaxis"
        && traces.has(TRACE_BAR_OR_AREA)
        && let Some(range) = js_object_prop(axis_obj, "range").filter(|n| n.kind() == "array")
    {
        let nums: Vec<f64> = range
            .named_children()
            .filter_map(|child| js_number(&unwrap_expr(child)))
            .collect();
        if let [lo, hi] = nums.as_slice()
            && *lo > 0.0
            && *hi > *lo
        {
            sink.push(
                Kind::NonZeroBaseline,
                "ts-plotly-nonzero-y",
                line,
                format!("Plotly bar or area `yaxis.range` starts at {lo} instead of zero."),
                3,
            );
        }
    }
    if ((axis_key == "yaxis" && traces.has(TRACE_VBAR))
        || (axis_key == "xaxis" && traces.has(TRACE_HBAR)))
        && js_object_prop(axis_obj, "type")
            .and_then(|v| javascript::string_literal(&v))
            .as_deref()
            == Some("log")
    {
        sink.push(
            Kind::LogScaleBars,
            &format!("ts-plotly-log-bars\n{axis_key}"),
            line,
            format!(
                "Plotly draws bars on logarithmic `{axis_key}`, distorting bar lengths. Use dots or points on log scales."
            ),
            3,
        );
    }
}

/// Static checks on a JS/TS Plotly `{ type: 'table', header: ..., cells: ... }` trace.
fn inspect_js_plotly_table(trace: &Node<'_>, line: usize, sink: &mut LineFindingSink<'_>) {
    if let Some(header) = js_object_prop(trace, "header")
        && let Some(values) = js_object_prop(&header, "values")
    {
        inspect_table_headers(
            &js_string_array(&values),
            "ts-table-header",
            |raw| format!("Plotly table header `{raw}` is a raw identifier or all-caps label."),
            line,
            sink,
        );
    }
    if let Some(cells) = js_object_prop(trace, "cells") {
        if let Some(fill) = js_object_prop(&cells, "fill")
            && let Some(color) = js_object_prop(&fill, "color")
            && color.kind() == "array"
        {
            let first = color.named_children().next().map(unwrap_expr);
            let colors = first
                .as_ref()
                .filter(|n| n.kind() == "array")
                .map_or_else(|| js_string_array(&color), js_string_array);
            if colors.len() >= 2 && colors.iter().collect::<BTreeSet<_>>().len() >= 2 {
                sink.push(
                    Kind::TableZebraStriping,
                    "ts-table-zebra",
                    line,
                    "Plotly table applies alternating row fill colors. Remove zebra striping.",
                    2,
                );
            }
        }
        if let Some(line_obj) = js_object_prop(&cells, "line")
            && let Some(width) = js_object_prop(&line_obj, "width").and_then(|v| js_number(&v))
            && width >= 2.0
        {
            sink.push(
                Kind::TableVerticalRules,
                "ts-table-borders",
                line,
                format!("Plotly table sets heavy cell borders (`line.width: {width}`)."),
                2,
            );
        }
    }
}

/// Static checks on React/TS AG Grid `columnDefs`, `gridOptions`, and `theme`.
fn inspect_ag_grid_props(
    col_defs: Option<&Node<'_>>,
    grid_opts: Option<&Node<'_>>,
    theme: Option<&Node<'_>>,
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
    if let Some(array) = col_defs.filter(|node| node.kind() == "array") {
        let columns = array
            .named_children()
            .map(unwrap_expr)
            .filter(|item| item.kind() == "object")
            .map(|item| AgGridColumn {
                line: item.start_pos().line() + 1,
                field: js_object_prop(&item, "field").and_then(|v| javascript::string_literal(&v)),
                header: js_object_prop(&item, "headerName")
                    .and_then(|v| javascript::string_literal(&v)),
                col_type: js_object_prop(&item, "type")
                    .and_then(|v| javascript::string_literal(&v)),
                data_type: js_object_prop(&item, "cellDataType")
                    .and_then(|v| javascript::string_literal(&v)),
                has_formatter: js_object_prop(&item, "valueFormatter").is_some(),
                has_right_cell_style: js_object_prop(&item, "cellStyle")
                    .is_some_and(|style| style.text().contains("right")),
                sort: js_object_prop(&item, "sort").and_then(|v| javascript::string_literal(&v)),
            })
            .collect();
        inspect_ag_grid_columns(columns, &TS_AG_GRID_DIALECT, &mut sink);
    }
    if let Some(opts) = grid_opts {
        inspect_ag_grid_options_text(&opts.text(), &TS_AG_GRID_DIALECT, line, &mut sink);
    }
    if let Some(theme_node) = theme {
        inspect_ag_grid_options_text(&theme_node.text(), &TS_AG_GRID_DIALECT, line, &mut sink);
    }
}
