//! Structural Python autofixes for Plotly and Matplotlib visualization rules.

use std::fmt::Write as _;

use super::call_edit::{insert_kwarg, replace_kwarg_value, target_call};
use super::python_edit::{
    call_arg_nodes, find_kw, find_kwarg_node, leaf_name, non_comment_children, split_assign_stmt,
    split_call_args, validate_edits,
};
use crate::names::statement_around;
use crate::syntax::{Node, keyword_arg, python_string_literal};
use crate::text_edit::Replacement;

#[derive(Clone, Copy, PartialEq, Eq)]
enum StringFlavor {
    Raw,
    Standard,
}

/// Converts an all-caps string body to sentence case while preserving HTML tags and escape sequences.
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

/// Converts an all-caps `plotly` title string literal to sentence case, preserving quotes and prefix.
pub(super) fn plotly_sentence_case_title(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    if matched.kind() != "string" {
        return None;
    }
    let mut start = String::new();
    let mut end = String::new();
    let mut content = String::new();
    for part in matched.children() {
        match part.kind().as_ref() {
            "string_start" => start.push_str(&part.text()),
            "string_content" => content.push_str(&part.text()),
            "string_end" => end.push_str(&part.text()),
            _ => return None,
        }
    }
    if start.is_empty() || end.is_empty() || content.is_empty() {
        return None;
    }
    let raw_string = start.contains(['r', 'R']);
    let flavor = if raw_string {
        StringFlavor::Raw
    } else {
        StringFlavor::Standard
    };
    let converted = sentence_case_content(&content, flavor);
    if converted == content {
        return None;
    }
    validate_edits(vec![Replacement {
        range: matched.range(),
        text: format!("{start}{converted}{end}"),
    }])
}

/// Rewrites 1x1 `make_subplots(specs=[[{"secondary_y": True}]])` into two stacked panels.
pub(super) fn plotly_split_dual_y_axis(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    let make_call = matched.ancestors().find(|n| {
        n.kind() == "call"
            && n.field("function")
                .and_then(|f| leaf_name(&f))
                .is_some_and(|name| name == "make_subplots")
    })?;
    if !is_1x1_secondary_y_specs(&make_call) {
        return None;
    }
    let stmt = statement_around(make_call.clone())?;
    let (lhs, rhs) = split_assign_stmt(&stmt)?;
    if lhs.kind() != "identifier" || rhs.range() != make_call.range() {
        return None;
    }
    let fig_var = lhs.text().into_owned();
    let (_, kwargs) = split_call_args(&make_call)?;
    let mut extra = String::new();
    for (k, v) in kwargs {
        if !matches!(k.as_str(), "specs" | "rows" | "cols" | "shared_xaxes") {
            let _ = write!(extra, ", {k}={}", v.text());
        }
    }
    let mut edits = vec![Replacement {
        range: make_call.range(),
        text: format!(
            "{}(rows=2, cols=1, shared_xaxes=True{extra})",
            make_call.field("function")?.text()
        ),
    }];
    collect_secondary_y_call_edits(&stmt, &fig_var, &mut edits)?;
    Some(edits)
}

/// Validates that `make_subplots` has 1x1 `specs=[[{"secondary_y": True}]]` and no grid > 1x1.
fn is_1x1_secondary_y_specs(call: &Node<'_>) -> bool {
    let one_or_absent = |name: &str| {
        keyword_arg(call, name).is_none_or(|v| v.kind() == "integer" && v.text() == "1")
    };
    if !one_or_absent("rows") || !one_or_absent("cols") {
        return false;
    }
    let Some(specs) = keyword_arg(call, "specs") else {
        return false;
    };
    if specs.kind() != "list" {
        return false;
    }
    let rows: Vec<Node<'_>> = specs
        .named_children()
        .filter(|n| n.kind() != "comment")
        .collect();
    if rows.len() != 1 || rows[0].kind() != "list" {
        return false;
    }
    let cols: Vec<Node<'_>> = rows[0]
        .named_children()
        .filter(|n| n.kind() != "comment")
        .collect();
    if cols.len() != 1 {
        return false;
    }
    match cols[0].kind().as_ref() {
        "dictionary" => {
            let pairs: Vec<Node<'_>> = cols[0]
                .named_children()
                .filter(|n| n.kind() == "pair")
                .collect();
            pairs.len() == 1
                && pairs[0]
                    .field("key")
                    .and_then(|k| python_string_literal(&k))
                    .is_some_and(|s| s == "secondary_y")
                && pairs[0].field("value").is_some_and(|v| v.kind() == "true")
        }
        "call" => {
            cols[0]
                .field("function")
                .is_some_and(|f| f.text() == "dict")
                && call_arg_nodes(&cols[0]).is_some_and(|args| {
                    args.len() == 1
                        && args[0].kind() == "keyword_argument"
                        && args[0]
                            .field("name")
                            .is_some_and(|n| n.text() == "secondary_y")
                        && args[0].field("value").is_some_and(|v| v.kind() == "true")
                })
        }
        _ => false,
    }
}

/// Rewrites `secondary_y=False|True` to `row=1, col=1` / `row=2, col=1` on `fig_var` calls.
fn collect_secondary_y_call_edits(
    make_stmt: &Node<'_>,
    fig_var: &str,
    edits: &mut Vec<Replacement>,
) -> Option<()> {
    for next in make_stmt.next_all() {
        if let Some((left, _)) = split_assign_stmt(&next)
            && left.kind() == "identifier"
            && left.text() == fig_var
        {
            break;
        }
        for call in next.dfs().filter(|n| n.kind() == "call") {
            let Some(func) = call.field("function") else {
                continue;
            };
            if func.kind() != "attribute"
                || func.field("object").is_none_or(|o| o.text() != fig_var)
                || func
                    .field("attribute")
                    .is_none_or(|a| !matches!(a.text().as_ref(), "add_trace" | "update_yaxes"))
            {
                continue;
            }
            let Some(kw) = find_kwarg_node(&call, "secondary_y") else {
                continue;
            };
            if keyword_arg(&call, "row").is_some() || keyword_arg(&call, "col").is_some() {
                return None;
            }
            let row = match kw.field("value")?.kind().as_ref() {
                "false" => 1,
                "true" => 2,
                _ => return None,
            };
            edits.push(Replacement {
                range: kw.range(),
                text: format!("row={row}, col=1"),
            });
        }
    }
    Some(())
}

/// Injects `shape="bullet"` into `go.Indicator`'s `gauge` config.
pub(super) fn plotly_gauge_bullet(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let Some(gauge) = keyword_arg(&call, "gauge") else {
        return Some(vec![insert_kwarg(
            &call,
            source,
            "gauge",
            "{\"shape\": \"bullet\"}",
        )?]);
    };
    if gauge.kind() == "call" && gauge.field("function").is_some_and(|f| f.text() == "dict") {
        let edit = if keyword_arg(&gauge, "shape").is_some() {
            replace_kwarg_value(&gauge, "shape", "\"bullet\"")?
        } else {
            insert_kwarg(&gauge, source, "shape", "\"bullet\"")?
        };
        return Some(vec![edit]);
    }
    if gauge.kind() == "dictionary" {
        return Some(vec![upsert_dict_pair(
            &gauge,
            source,
            "shape",
            "\"bullet\"",
        )?]);
    }
    None
}

/// Inserts or updates a literal string key in a Python dictionary literal `{...}`.
fn upsert_dict_pair(dict: &Node<'_>, source: &str, key: &str, value: &str) -> Option<Replacement> {
    let items: Vec<Node<'_>> = dict
        .named_children()
        .filter(|n| n.kind() != "comment")
        .collect();
    if items.iter().any(|n| n.kind() == "dictionary_splat") {
        return None;
    }
    for item in &items {
        if item.kind() == "pair"
            && item
                .field("key")
                .and_then(|k| python_string_literal(&k))
                .is_some_and(|k| k == key)
        {
            let val = item.field("value")?;
            return Some(Replacement {
                range: val.range(),
                text: value.to_owned(),
            });
        }
    }
    let close = dict.range().end.checked_sub(1)?;
    let pair = format!("\"{key}\": {value}");
    let Some(last) = items.last() else {
        return Some(Replacement {
            range: close..close,
            text: pair,
        });
    };
    let tail = source.get(last.range().end..close)?;
    let text = if tail.contains(',') {
        format!(" {pair}")
    } else {
        format!(", {pair}")
    };
    Some(Replacement {
        range: close..close,
        text,
    })
}

/// Rewrites `px.pie` / `go.Pie` into horizontal `px.bar` / `go.Bar`, bailing on pie-only kwargs.
pub(super) fn plotly_pie_to_bar(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let func = call.field("function")?;
    if func.kind() != "attribute" {
        return None;
    }
    let attr = func.field("attribute")?;
    let (new_fn, label_kw) = match attr.text().as_ref() {
        "pie" => ("bar", "names"),
        "Pie" => ("Bar", "labels"),
        _ => return None,
    };
    let (_, kwargs) = split_call_args(&call)?;
    if kwargs
        .iter()
        .any(|(k, _)| matches!(k.as_str(), "x" | "y" | "orientation"))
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
    let val_node = find_kwarg_node(&call, "values")?.field("name")?;
    let mut edits = vec![
        Replacement {
            range: attr.range(),
            text: new_fn.to_owned(),
        },
        Replacement {
            range: val_node.range(),
            text: "x".to_owned(),
        },
        insert_kwarg(&call, source, "orientation", "\"h\"")?,
    ];
    if let Some(label_node) = find_kwarg_node(&call, label_kw).and_then(|n| n.field("name")) {
        edits.push(Replacement {
            range: label_node.range(),
            text: "y".to_owned(),
        });
    }
    let drop_list: Vec<String> = drop_keys
        .iter()
        .filter(|k| kwargs.iter().any(|(name, _)| name == *k))
        .map(|k| (*k).to_owned())
        .collect();
    if !drop_list.is_empty() {
        let drop_spec = crate::rewrite::call_edit::CallEditSpec {
            delete_kwarg: drop_list,
            ..Default::default()
        };
        let drop_edits = crate::rewrite::call_edit::apply_call_edit(&drop_spec, &call, source)?;
        edits.extend(drop_edits);
    }
    validate_edits(edits)
}

/// Rewrites `px.bar_polar` / `go.Barpolar` into `px.bar` / `go.Bar`, bailing on polar-only kwargs.
pub(super) fn plotly_polar_bar_to_bar(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let func = call.field("function")?;
    if func.kind() != "attribute" {
        return None;
    }
    let attr = func.field("attribute")?;
    let new_fn = match attr.text().as_ref() {
        "bar_polar" => "bar",
        "Barpolar" => "Bar",
        _ => return None,
    };
    let (_, kwargs) = split_call_args(&call)?;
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
    if kwargs.iter().any(|(k, _)| disallowed.contains(&k.as_str())) {
        return None;
    }
    let r_node = find_kwarg_node(&call, "r")?.field("name")?;
    let theta_node = find_kwarg_node(&call, "theta")?.field("name")?;
    Some(vec![
        Replacement {
            range: attr.range(),
            text: new_fn.to_owned(),
        },
        Replacement {
            range: r_node.range(),
            text: "y".to_owned(),
        },
        Replacement {
            range: theta_node.range(),
            text: "x".to_owned(),
        },
    ])
}

fn frame_col_subscript(node: &Node<'_>) -> Option<(String, String)> {
    if node.kind() != "subscript" {
        return None;
    }
    let frame = node.field("value").filter(|v| v.kind() == "identifier")?;
    let col = node.field("subscript")?;
    python_string_literal(&col)?;
    Some((frame.text().into_owned(), col.text().into_owned()))
}

pub(super) fn matplotlib_to_plotly(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let func = call.field("function")?;
    let fn_name = leaf_name(&func)?;
    let (pos, kwargs) = split_call_args(&call)?;
    if matches!(fn_name.as_str(), "scatter" | "plot" | "bar") {
        let px_kind = match fn_name.as_str() {
            "scatter" => "scatter",
            "plot" => "line",
            "bar" => "bar",
            _ => return None,
        };
        let [a, b] = pos.as_slice() else {
            return None;
        };
        let (df_a, col_a) = frame_col_subscript(a)?;
        let (df_b, col_b) = frame_col_subscript(b)?;
        if df_a != df_b {
            return None;
        }
        return Some(vec![Replacement {
            range: call.range(),
            text: format!("px.{px_kind}({df_a}, x={col_a}, y={col_b})"),
        }]);
    }
    if fn_name == "hist" {
        let [a] = pos.as_slice() else {
            return None;
        };
        let (df, col) = frame_col_subscript(a)?;
        let mut parts = vec![df, format!("x={col}")];
        if let Some(bins) = find_kw(&kwargs, "bins") {
            parts.push(format!("nbins={}", bins.text()));
        }
        return Some(vec![Replacement {
            range: call.range(),
            text: format!("px.histogram({})", parts.join(", ")),
        }]);
    }
    let px_kind = match fn_name.as_str() {
        "scatterplot" => "scatter",
        "lineplot" => "line",
        "barplot" => "bar",
        "histplot" => "histogram",
        "boxplot" => "box",
        _ => return None,
    };
    let data = find_kw(&kwargs, "data")
        .or_else(|| pos.first())
        .filter(|n| n.kind() == "identifier")?;
    let mut parts = vec![data.text().into_owned()];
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
    Some(vec![Replacement {
        range: call.range(),
        text: format!("px.{px_kind}({})", parts.join(", ")),
    }])
}

pub(super) fn plotly_minimal_box_ink(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let func = call.field("function")?;
    let fn_name = leaf_name(&func)?;
    if fn_name == "box" {
        let add_pts = insert_kwarg(&call, source, "points", "False")?;
        let end = call.range().end;
        return Some(vec![
            add_pts,
            Replacement {
                range: end..end,
                text: ".update_traces(fillcolor=\"rgba(0,0,0,0)\", line_width=1)".to_owned(),
            },
        ]);
    }
    if fn_name == "Box" {
        let args = call.field("arguments")?;
        let close = args.range().end.checked_sub(1)?;
        let prefix = if non_comment_children(&args).is_empty() {
            ""
        } else if source[..close].trim_end().ends_with(',') {
            " "
        } else {
            ", "
        };
        return Some(vec![Replacement {
            range: close..close,
            text: format!("{prefix}boxpoints=False, fillcolor=\"rgba(0,0,0,0)\", line_width=1"),
        }]);
    }
    None
}

pub(super) fn plotly_small_bar_to_table(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let func = call.field("function")?;
    let fn_name = leaf_name(&func)?;
    if !matches!(fn_name.as_str(), "bar" | "Bar" | "pie" | "Pie") {
        return None;
    }
    let (pos, kwargs) = split_call_args(&call)?;
    if !pos.is_empty() {
        return None;
    }
    let (names_expr, vals_expr) = match fn_name.as_str() {
        "pie" => (find_kw(&kwargs, "names")?, find_kw(&kwargs, "values")?),
        "Pie" => (find_kw(&kwargs, "labels")?, find_kw(&kwargs, "values")?),
        _ => {
            let is_horiz = find_kw(&kwargs, "orientation")
                .and_then(|v| python_string_literal(v))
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
    let text = if matches!(fn_name.as_str(), "bar" | "pie") {
        format!("go.Figure({table})")
    } else {
        table
    };
    Some(vec![Replacement {
        range: call.range(),
        text,
    }])
}

/// Builds `.add_annotation(...)` at the final point of a trace with `x`, `y`, and `name` kwargs.
fn trace_end_annotation(t_kw: &[(String, Node<'_>)]) -> Option<String> {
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

pub(super) fn plotly_direct_line_labels(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let func = call.field("function")?;
    let fn_name = leaf_name(&func)?;
    if matches!(fn_name.as_str(), "Figure" | "FigureWidget") {
        let (pos, kwargs) = split_call_args(&call)?;
        let list_node = find_kw(&kwargs, "data")
            .or_else(|| pos.first())
            .filter(|n| n.kind() == "list")?;
        let mut annotations = Vec::new();
        for item in non_comment_children(list_node) {
            if item.kind() != "call" {
                continue;
            }
            let Some((_, t_kw)) = split_call_args(&item) else {
                continue;
            };
            annotations.extend(trace_end_annotation(&t_kw));
        }
        let end = call.range().end;
        let chain = format!(".update_layout(showlegend=False){}", annotations.join(""));
        return Some(vec![Replacement {
            range: end..end,
            text: chain,
        }]);
    }
    if fn_name == "line" {
        let end = call.range().end;
        return Some(vec![Replacement {
            range: end..end,
            text: ".update_layout(showlegend=False)".to_owned(),
        }]);
    }
    if fn_name == "add_trace" {
        let (pos, _) = split_call_args(&call)?;
        let trace = pos.first().filter(|n| n.kind() == "call")?;
        let (_, t_kw) = split_call_args(trace)?;
        let end = call.range().end;
        let annotation = trace_end_annotation(&t_kw).unwrap_or_default();
        return Some(vec![Replacement {
            range: end..end,
            text: format!(".update_layout(showlegend=False){annotation}"),
        }]);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::parse;
    use crate::text_edit::splice;

    fn apply_edits(source: &str, edits: &[Replacement]) -> String {
        let mut sorted: Vec<&Replacement> = edits.iter().collect();
        sorted.sort_by_key(|edit| (edit.range.start, edit.range.end));
        splice(source, &sorted)
    }

    #[test]
    fn pie_to_bar_bails_when_pie_only_kwarg_cannot_be_deleted() {
        let commented = "px.pie(\n    df,\n    values=\"v\",\n    names=\"n\",\n    hole=0.3,  # donut\n    title=\"T\",\n)\n";
        let root = parse(commented);
        let call = root
            .root()
            .dfs()
            .find(|n| n.kind() == "call")
            .expect("pie call");
        assert!(plotly_pie_to_bar(&call, commented).is_none());

        let clean = "px.pie(df, values=\"v\", names=\"n\", hole=0.3, title=\"T\")\n";
        let root = parse(clean);
        let call = root
            .root()
            .dfs()
            .find(|n| n.kind() == "call")
            .expect("pie call");
        let edits = plotly_pie_to_bar(&call, clean).expect("edits");
        let out = apply_edits(clean, &edits);
        assert_eq!(
            out,
            "px.bar(df, x=\"v\", y=\"n\", title=\"T\", orientation=\"h\")\n"
        );
    }

    #[test]
    fn direct_line_labels_formats_figure_and_add_trace_annotations() {
        let fig_src = "go.Figure([go.Scatter(x=xs, y=ys, name=\"a\")])\n";
        let root = parse(fig_src);
        let call = root
            .root()
            .dfs()
            .find(|n| n.kind() == "call")
            .expect("figure call");
        let edits = plotly_direct_line_labels(&call).expect("edits");
        let out = apply_edits(fig_src, &edits);
        assert_eq!(
            out,
            "go.Figure([go.Scatter(x=xs, y=ys, name=\"a\")]).update_layout(showlegend=False).add_annotation(x=xs[-1], y=ys[-1], text=\"a\", showarrow=False)\n"
        );

        let add_src = "fig.add_trace(go.Scatter(x=xs, y=ys, name=\"a\"))\n";
        let root = parse(add_src);
        let call = root
            .root()
            .dfs()
            .find(|n| n.kind() == "call")
            .expect("add_trace call");
        let edits = plotly_direct_line_labels(&call).expect("edits");
        let out = apply_edits(add_src, &edits);
        assert_eq!(
            out,
            "fig.add_trace(go.Scatter(x=xs, y=ys, name=\"a\")).update_layout(showlegend=False).add_annotation(x=xs[-1], y=ys[-1], text=\"a\", showarrow=False)\n"
        );

        let unnamed_src = "fig.add_trace(go.Scatter(x=xs, y=ys))\n";
        let root = parse(unnamed_src);
        let call = root
            .root()
            .dfs()
            .find(|n| n.kind() == "call")
            .expect("add_trace call");
        let edits = plotly_direct_line_labels(&call).expect("edits");
        let out = apply_edits(unnamed_src, &edits);
        assert_eq!(
            out,
            "fig.add_trace(go.Scatter(x=xs, y=ys)).update_layout(showlegend=False)\n"
        );
    }
}
