//! Structural Python autofixes for Plotly and Matplotlib visualization rules.

use std::fmt::Write as _;

use xpd_fix::Edit;
use xpd_fix::build::CallEditor;
use xpd_fix::edit::{insert, replace};
use xpd_python::query::{keyword_arg, python_string_literal};
use xpd_python::{PyNode, SynField, SynKind};

use super::common::{
    call_arg_nodes, find_kw, find_kwarg_node, leaf_name, non_comment_children, split_assign_stmt,
    split_call_args, statement_around, validate_edits,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum StringFlavor {
    Raw,
    Standard,
}

/// Converts an all-caps string body to sentence case while preserving HTML tags and escape
/// sequences.
fn sentence_case_content(content: &str, flavor: StringFlavor) -> String {
    let mut out = String::with_capacity(content.len());
    let mut in_tag = false;
    let mut escaped = false;
    let mut seen_letter = false;
    for ch in content.chars() {
        if escaped {
            out.push(ch);
            escaped = false;
            continue;
        }
        if flavor == StringFlavor::Standard && ch == '\\' {
            out.push(ch);
            escaped = true;
            continue;
        }
        if ch == '<' {
            out.push(ch);
            in_tag = true;
            continue;
        }
        if ch == '>' {
            out.push(ch);
            in_tag = false;
            continue;
        }
        if in_tag {
            out.push(ch);
            continue;
        }
        if ch.is_alphabetic() {
            if seen_letter {
                for lower in ch.to_lowercase() {
                    out.push(lower);
                }
            } else {
                for upper in ch.to_uppercase() {
                    out.push(upper);
                }
                seen_letter = true;
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Converts an all-caps `plotly` title string literal to sentence case, preserving quotes and
/// prefix.
pub fn plotly_sentence_case_title(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    if matched.kind() != SynKind::String {
        return None;
    }
    let mut start = String::new();
    let mut end = String::new();
    let mut content = String::new();
    for part in matched.children() {
        match part.kind() {
            SynKind::StringStart => start.push_str(part.text()),
            SynKind::StringContent => content.push_str(part.text()),
            SynKind::StringEnd => end.push_str(part.text()),
            _ => return None,
        }
    }
    if start.is_empty() || end.is_empty() || content.is_empty() {
        return None;
    }
    let flavor = if start.contains(['r', 'R']) {
        StringFlavor::Raw
    } else {
        StringFlavor::Standard
    };
    let converted = sentence_case_content(&content, flavor);
    if converted == content {
        return None;
    }
    validate_edits(vec![replace(
        matched.range(),
        format!("{start}{converted}{end}"),
    )])
}

/// Rewrites 1x1 `make_subplots(specs=[[{"secondary_y": True}]])` into two stacked panels.
pub fn plotly_split_dual_y_axis(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let make_call = matched.ancestors().find(|n| {
        n.kind() == SynKind::Call
            && n.field(SynField::Function)
                .and_then(leaf_name)
                .is_some_and(|name| name == "make_subplots")
    })?;
    if !is_1x1_secondary_y_specs(make_call) {
        return None;
    }
    let stmt = statement_around(make_call)?;
    let (lhs, rhs) = split_assign_stmt(stmt)?;
    if lhs.kind() != SynKind::Identifier || rhs.range() != make_call.range() {
        return None;
    }
    let fig_var = lhs.text();
    let (_, kwargs) = split_call_args(make_call)?;
    let mut extra = String::new();
    for (k, v) in kwargs {
        if !matches!(k, "specs" | "rows" | "cols" | "shared_xaxes") {
            let _ = write!(extra, ", {k}={}", v.text());
        }
    }
    let mut edits = vec![replace(
        make_call.range(),
        format!(
            "{}(rows=2, cols=1, shared_xaxes=True{extra})",
            make_call.field(SynField::Function)?.text()
        ),
    )];
    collect_secondary_y_call_edits(stmt, fig_var, &mut edits)?;
    validate_edits(edits)
}

/// Validates that `make_subplots` has 1x1 `specs=[[{"secondary_y": True}]]` and no grid > 1x1.
fn is_1x1_secondary_y_specs(call: PyNode<'_>) -> bool {
    let one_or_absent = |name: &str| {
        keyword_arg(call, name).is_none_or(|v| v.kind() == SynKind::Integer && v.text() == "1")
    };
    if !one_or_absent("rows") || !one_or_absent("cols") {
        return false;
    }
    let Some(specs) = keyword_arg(call, "specs") else {
        return false;
    };
    if specs.kind() != SynKind::List {
        return false;
    }
    let rows = non_comment_children(specs);
    if rows.len() != 1 || rows[0].kind() != SynKind::List {
        return false;
    }
    let cols = non_comment_children(rows[0]);
    if cols.len() != 1 {
        return false;
    }
    match cols[0].kind() {
        SynKind::Dictionary => {
            let pairs: Vec<PyNode<'_>> = cols[0]
                .named_children()
                .filter(|n| n.kind() == SynKind::Pair)
                .collect();
            pairs.len() == 1
                && pairs[0]
                    .field(SynField::Key)
                    .and_then(python_string_literal)
                    .is_some_and(|s| s == "secondary_y")
                && pairs[0]
                    .field(SynField::Value)
                    .is_some_and(|v| v.kind() == SynKind::True)
        }
        SynKind::Call => {
            cols[0]
                .field(SynField::Function)
                .is_some_and(|f| f.text() == "dict")
                && call_arg_nodes(cols[0]).is_some_and(|args| {
                    args.len() == 1
                        && args[0].kind() == SynKind::KeywordArgument
                        && args[0]
                            .field(SynField::Name)
                            .is_some_and(|n| n.text() == "secondary_y")
                        && args[0]
                            .field(SynField::Value)
                            .is_some_and(|v| v.kind() == SynKind::True)
                })
        }
        _ => false,
    }
}

/// Rewrites `secondary_y=False|True` to `row=1, col=1` / `row=2, col=1` on `fig_var` calls.
fn collect_secondary_y_call_edits(
    make_stmt: PyNode<'_>,
    fig_var: &str,
    edits: &mut Vec<Edit>,
) -> Option<()> {
    for next in make_stmt.next_all() {
        if let Some((left, _)) = split_assign_stmt(next)
            && left.kind() == SynKind::Identifier
            && left.text() == fig_var
        {
            break;
        }
        for call in next.dfs().filter(|n| n.kind() == SynKind::Call) {
            let Some(func) = call.field(SynField::Function) else {
                continue;
            };
            if func.kind() != SynKind::Attribute
                || func
                    .field(SynField::Object)
                    .is_none_or(|o| o.text() != fig_var)
                || func
                    .field(SynField::Attribute)
                    .is_none_or(|a| !matches!(a.text(), "add_trace" | "update_yaxes"))
            {
                continue;
            }
            let Some(kw) = find_kwarg_node(call, "secondary_y") else {
                continue;
            };
            if keyword_arg(call, "row").is_some() || keyword_arg(call, "col").is_some() {
                return None;
            }
            let row = match kw.field(SynField::Value)?.kind() {
                SynKind::False => 1,
                SynKind::True => 2,
                _ => return None,
            };
            edits.push(replace(kw.range(), format!("row={row}, col=1")));
        }
    }
    Some(())
}

/// Injects `shape="bullet"` into `go.Indicator`'s `gauge` config.
pub fn plotly_gauge_bullet(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let editor = CallEditor::around(matched)?;
    let Some(gauge) = editor.value("gauge") else {
        return validate_edits(vec![
            editor.add_keyword("gauge", "{\"shape\": \"bullet\"}")?,
        ]);
    };
    if gauge.kind() == SynKind::Call
        && gauge
            .field(SynField::Function)
            .is_some_and(|f| f.text() == "dict")
    {
        let gauge_editor = CallEditor::new(gauge)?;
        return validate_edits(vec![gauge_editor.upsert_keyword("shape", "\"bullet\"")?]);
    }
    if gauge.kind() == SynKind::Dictionary {
        return validate_edits(vec![upsert_dict_pair(gauge, "shape", "\"bullet\"")?]);
    }
    None
}

/// Inserts or updates a literal string key in a Python dictionary literal `{...}`.
fn upsert_dict_pair(dict: PyNode<'_>, key: &str, value: &str) -> Option<Edit> {
    let items = non_comment_children(dict);
    if items.iter().any(|n| n.kind() == SynKind::DictionarySplat) {
        return None;
    }
    for item in &items {
        if item.kind() == SynKind::Pair
            && item
                .field(SynField::Key)
                .and_then(python_string_literal)
                .is_some_and(|k| k == key)
        {
            let val = item.field(SynField::Value)?;
            return Some(replace(val.range(), value));
        }
    }
    let close = dict.range().end.checked_sub(1)?;
    let pair = format!("\"{key}\": {value}");
    let Some(last) = items.last() else {
        return Some(insert(close, pair));
    };
    let tail = dict.source().get(last.range().end..close)?;
    let text = if tail.contains(',') {
        format!(" {pair}")
    } else {
        format!(", {pair}")
    };
    Some(insert(close, text))
}

/// Rewrites `px.pie` / `go.Pie` into horizontal `px.bar` / `go.Bar`, bailing on pie-only kwargs.
pub fn plotly_pie_to_bar(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let editor = CallEditor::around(matched)?;
    let func = editor.callee()?;
    if func.kind() != SynKind::Attribute {
        return None;
    }
    let attr = func.field(SynField::Attribute)?;
    let (new_fn, label_kw) = match attr.text() {
        "pie" => ("bar", "names"),
        "Pie" => ("Bar", "labels"),
        _ => return None,
    };
    let (_, kwargs) = split_call_args(editor.call())?;
    if kwargs
        .iter()
        .any(|(k, _)| matches!(*k, "x" | "y" | "orientation"))
    {
        return None;
    }
    let drop_keys = [
        "hole",
        "pull",
        "domain",
        "textinfo",
        "rotation",
        "direction",
        "sort",
        "scalegroup",
        "insidetextorientation",
    ];
    let mut edits = vec![
        editor.rename(new_fn)?,
        editor.rename_keyword("values", "x")?,
        editor.add_keyword("orientation", "\"h\"")?,
    ];
    if let Some(rename_label) = editor.rename_keyword(label_kw, "y") {
        edits.push(rename_label);
    }
    if drop_keys
        .iter()
        .any(|key| kwargs.iter().any(|(name, _)| name == key))
    {
        edits.extend(editor.remove_keywords(&drop_keys)?);
    }
    validate_edits(edits)
}

/// Rewrites `px.bar_polar` / `go.Barpolar` into `px.bar` / `go.Bar`, bailing on polar-only
/// kwargs.
pub fn plotly_polar_bar_to_bar(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let editor = CallEditor::around(matched)?;
    let func = editor.callee()?;
    if func.kind() != SynKind::Attribute {
        return None;
    }
    let attr = func.field(SynField::Attribute)?;
    let new_fn = match attr.text() {
        "bar_polar" => "bar",
        "Barpolar" => "Bar",
        _ => return None,
    };
    let (_, kwargs) = split_call_args(editor.call())?;
    let disallowed = [
        "direction",
        "start_angle",
        "range_r",
        "range_theta",
        "log_r",
        "thetaunit",
        "r0",
        "dr",
        "theta0",
        "dtheta",
        "subplot",
        "x",
        "y",
    ];
    if kwargs.iter().any(|(k, _)| disallowed.contains(k)) {
        return None;
    }
    validate_edits(vec![
        editor.rename(new_fn)?,
        editor.rename_keyword("r", "y")?,
        editor.rename_keyword("theta", "x")?,
    ])
}

fn frame_col_subscript(node: PyNode<'_>) -> Option<(&str, &str)> {
    if node.kind() != SynKind::Subscript {
        return None;
    }
    let frame = node
        .field(SynField::Value)
        .filter(|v| v.kind() == SynKind::Identifier)?;
    let col = node.field(SynField::Subscript)?;
    python_string_literal(col)?;
    Some((frame.text(), col.text()))
}

/// Rewrites Matplotlib / Seaborn frame plots onto Plotly Express equivalents.
pub fn matplotlib_to_plotly(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let editor = CallEditor::around(matched)?;
    let call = editor.call();
    let fn_name = leaf_name(editor.callee()?)?;
    let (pos, kwargs) = split_call_args(call)?;
    if matches!(fn_name, "scatter" | "plot" | "bar") {
        let px_kind = match fn_name {
            "scatter" => "scatter",
            "plot" => "line",
            "bar" => "bar",
            _ => return None,
        };
        let [a, b] = pos.as_slice() else {
            return None;
        };
        let (df_a, col_a) = frame_col_subscript(*a)?;
        let (df_b, col_b) = frame_col_subscript(*b)?;
        if df_a != df_b {
            return None;
        }
        return validate_edits(vec![replace(
            call.range(),
            format!("px.{px_kind}({df_a}, x={col_a}, y={col_b})"),
        )]);
    }
    if fn_name == "hist" {
        let [a] = pos.as_slice() else {
            return None;
        };
        let (df, col) = frame_col_subscript(*a)?;
        let mut parts = vec![df.to_owned(), format!("x={col}")];
        if let Some(bins) = find_kw(&kwargs, "bins") {
            parts.push(format!("nbins={}", bins.text()));
        }
        return validate_edits(vec![replace(
            call.range(),
            format!("px.histogram({})", parts.join(", ")),
        )]);
    }
    let px_kind = match fn_name {
        "scatterplot" => "scatter",
        "lineplot" => "line",
        "barplot" => "bar",
        "histplot" => "histogram",
        "boxplot" => "box",
        _ => return None,
    };
    let data = find_kw(&kwargs, "data")
        .or_else(|| pos.first().copied())
        .filter(|n| n.kind() == SynKind::Identifier)?;
    let mut parts = vec![data.text().to_owned()];
    if let Some(x) = find_kw(&kwargs, "x") {
        parts.push(format!("x={}", x.text()));
    }
    if let Some(y) = find_kw(&kwargs, "y") {
        parts.push(format!("y={}", y.text()));
    }
    if let Some(hue) = find_kw(&kwargs, "hue") {
        parts.push(format!("color={}", hue.text()));
    }
    if parts.len() < 2 {
        return None;
    }
    validate_edits(vec![replace(
        call.range(),
        format!("px.{px_kind}({})", parts.join(", ")),
    )])
}

/// Applies low-ink styling defaults to `px.box(...)` and `go.Box(...)` calls.
pub fn plotly_minimal_box_ink(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let editor = CallEditor::around(matched)?;
    let call = editor.call();
    let fn_name = leaf_name(editor.callee()?)?;
    if fn_name == "box" {
        let add_pts = editor.add_keyword("points", "False")?;
        let end = call.range().end;
        return validate_edits(vec![
            add_pts,
            insert(
                end,
                ".update_traces(fillcolor=\"rgba(0,0,0,0)\", line_width=1)",
            ),
        ]);
    }
    if fn_name == "Box" {
        let args = call.field(SynField::Arguments)?;
        let close = args.range().end.checked_sub(1)?;
        let prefix = if non_comment_children(args).is_empty() {
            ""
        } else if call.source()[..close].trim_end().ends_with(',') {
            " "
        } else {
            ", "
        };
        return validate_edits(vec![insert(
            close,
            format!("{prefix}boxpoints=False, fillcolor=\"rgba(0,0,0,0)\", line_width=1"),
        )]);
    }
    None
}

/// Replaces small-category bar or pie charts with `go.Table(...)`.
pub fn plotly_small_bar_to_table(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let editor = CallEditor::around(matched)?;
    let call = editor.call();
    let fn_name = leaf_name(editor.callee()?)?;
    if !matches!(fn_name, "bar" | "Bar" | "pie" | "Pie") {
        return None;
    }
    let (pos, kwargs) = split_call_args(call)?;
    if !pos.is_empty() {
        return None;
    }
    let (names_expr, vals_expr) = match fn_name {
        "pie" => (find_kw(&kwargs, "names")?, find_kw(&kwargs, "values")?),
        "Pie" => (find_kw(&kwargs, "labels")?, find_kw(&kwargs, "values")?),
        _ => {
            let is_horiz = find_kw(&kwargs, "orientation")
                .and_then(python_string_literal)
                .is_some_and(|s| s == "h");
            if is_horiz {
                (find_kw(&kwargs, "y")?, find_kw(&kwargs, "x")?)
            } else {
                (find_kw(&kwargs, "x")?, find_kw(&kwargs, "y")?)
            }
        }
    };
    let table = format!(
        "go.Table(cells=dict(values=[{}, {}]))",
        names_expr.text(),
        vals_expr.text()
    );
    let text = if matches!(fn_name, "bar" | "pie") {
        format!("go.Figure({table})")
    } else {
        table
    };
    validate_edits(vec![replace(call.range(), text)])
}

/// Builds `.add_annotation(...)` at the final point of a trace with `x`, `y`, and `name` kwargs.
fn trace_end_annotation(t_kw: &[(&str, PyNode<'_>)]) -> Option<String> {
    let (x, y, name) = (
        find_kw(t_kw, "x")?,
        find_kw(t_kw, "y")?,
        find_kw(t_kw, "name")?,
    );
    Some(format!(
        ".add_annotation(x={}[-1], y={}[-1], text={}, showarrow=False)",
        x.text(),
        y.text(),
        name.text()
    ))
}

/// Hides the legend and attaches direct end-of-line annotations on Plotly line figures.
pub fn plotly_direct_line_labels(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let editor = CallEditor::around(matched)?;
    let call = editor.call();
    let fn_name = leaf_name(editor.callee()?)?;
    if matches!(fn_name, "Figure" | "FigureWidget") {
        let (pos, kwargs) = split_call_args(call)?;
        let list_node = find_kw(&kwargs, "data")
            .or_else(|| pos.first().copied())
            .filter(|n| n.kind() == SynKind::List)?;
        let mut annotations = Vec::new();
        for item in non_comment_children(list_node) {
            if item.kind() != SynKind::Call {
                continue;
            }
            let Some((_, t_kw)) = split_call_args(item) else {
                continue;
            };
            annotations.extend(trace_end_annotation(&t_kw));
        }
        let end = call.range().end;
        let chain = format!(".update_layout(showlegend=False){}", annotations.join(""));
        return validate_edits(vec![insert(end, chain)]);
    }
    if fn_name == "line" {
        return validate_edits(vec![insert(
            call.range().end,
            ".update_layout(showlegend=False)",
        )]);
    }
    if fn_name == "add_trace" {
        let (pos, _) = split_call_args(call)?;
        let trace = pos.first().copied().filter(|n| n.kind() == SynKind::Call)?;
        let (_, t_kw) = split_call_args(trace)?;
        let annotation = trace_end_annotation(&t_kw).unwrap_or_default();
        return validate_edits(vec![insert(
            call.range().end,
            format!(".update_layout(showlegend=False){annotation}"),
        )]);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use xpd_fix::edit::splice;
    use xpd_python::SyntaxView;

    fn apply_call(source: &str, fixer: impl Fn(PyNode<'_>) -> Option<Vec<Edit>>) -> Option<String> {
        let view = SyntaxView::parse(source);
        let call = view
            .root(source)
            .dfs()
            .find(|n| n.kind() == SynKind::Call)?;
        let edits = fixer(call)?;
        Some(splice(source, &edits))
    }

    #[test]
    fn pie_to_bar_bails_when_pie_only_kwarg_cannot_be_deleted() {
        let commented = "px.pie(\n    df,\n    values=\"v\",\n    names=\"n\",\n    hole=0.3,  # donut\n    title=\"T\",\n)\n";
        assert!(apply_call(commented, plotly_pie_to_bar).is_none());

        let clean = "px.pie(df, values=\"v\", names=\"n\", hole=0.3, title=\"T\")\n";
        assert_eq!(
            apply_call(clean, plotly_pie_to_bar).as_deref(),
            Some("px.bar(df, x=\"v\", y=\"n\", title=\"T\", orientation=\"h\")\n")
        );
    }

    #[test]
    fn direct_line_labels_formats_figure_and_add_trace_annotations() {
        assert_eq!(
            apply_call(
                "go.Figure([go.Scatter(x=xs, y=ys, name=\"a\")])\n",
                plotly_direct_line_labels
            )
            .as_deref(),
            Some(
                "go.Figure([go.Scatter(x=xs, y=ys, name=\"a\")]).update_layout(showlegend=False).add_annotation(x=xs[-1], y=ys[-1], text=\"a\", showarrow=False)\n"
            )
        );
        assert_eq!(
            apply_call(
                "fig.add_trace(go.Scatter(x=xs, y=ys, name=\"a\"))\n",
                plotly_direct_line_labels
            )
            .as_deref(),
            Some(
                "fig.add_trace(go.Scatter(x=xs, y=ys, name=\"a\")).update_layout(showlegend=False).add_annotation(x=xs[-1], y=ys[-1], text=\"a\", showarrow=False)\n"
            )
        );
        assert_eq!(
            apply_call(
                "fig.add_trace(go.Scatter(x=xs, y=ys))\n",
                plotly_direct_line_labels
            )
            .as_deref(),
            Some("fig.add_trace(go.Scatter(x=xs, y=ys)).update_layout(showlegend=False)\n")
        );
    }
}
