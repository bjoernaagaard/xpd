//! Option A direct unsafe structural rewriters (Slice 1: 8 rules).

use ast_grep_core::{NodeMatch, tree_sitter::StrDoc};
use ast_grep_language::SupportLang;
use serde::Deserialize;

use super::call_edit::{insert_kwarg, target_call};
use crate::syntax::{Node, string_literal};
use crate::text_edit::Replacement;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum OptionAFix {
    MatplotlibToPlotly,
    PlotlyMinimalBoxInk,
    PlotlySmallBarToTable,
    PlotlyDirectLineLabels,
    SkfolioGridToOnline,
    SklegoDictMapperToFunc,
    NumpySliceFillSearchsorted,
    PandasRepeatedResetIndex,
    CitationToReferences,
}

pub(crate) fn build_fix(
    spec: OptionAFix,
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let node: &Node<'_> = matched;
    match spec {
        OptionAFix::MatplotlibToPlotly => matplotlib_to_plotly(node),
        OptionAFix::PlotlyMinimalBoxInk => plotly_minimal_box_ink(node, source),
        OptionAFix::PlotlySmallBarToTable => plotly_small_bar_to_table(node),
        OptionAFix::PlotlyDirectLineLabels => plotly_direct_line_labels(node),
        OptionAFix::SkfolioGridToOnline => skfolio_grid_to_online(node),
        OptionAFix::SklegoDictMapperToFunc => sklego_dict_mapper_to_func(node),
        OptionAFix::NumpySliceFillSearchsorted => numpy_slice_fill_searchsorted(node, source),
        OptionAFix::PandasRepeatedResetIndex => pandas_repeated_reset_index(node, source),
        OptionAFix::CitationToReferences => {
            crate::reference_rules::docstring_citation_fix(node, source)
        }
    }
}

fn non_comment_children<'t>(node: &Node<'t>) -> Vec<Node<'t>> {
    node.named_children()
        .filter(|child| child.kind() != "comment")
        .collect()
}

type SplitArgs<'t> = (Vec<Node<'t>>, Vec<(String, Node<'t>)>);

fn split_call_args<'t>(call: &Node<'t>) -> Option<SplitArgs<'t>> {
    let args = call.field("arguments")?;
    let mut pos = Vec::new();
    let mut kwargs = Vec::new();
    for item in non_comment_children(&args) {
        match item.kind().as_ref() {
            "list_splat" | "dictionary_splat" => return None,
            "keyword_argument" => {
                let name = item.field("name")?.text().into_owned();
                let value = item.field("value")?;
                kwargs.push((name, value));
            }
            _ => pos.push(item),
        }
    }
    Some((pos, kwargs))
}

fn leaf_name(node: &Node<'_>) -> Option<String> {
    match node.kind().as_ref() {
        "identifier" => Some(node.text().into_owned()),
        "attribute" => Some(node.field("attribute")?.text().into_owned()),
        _ => None,
    }
}

fn find_kw<'a, 't>(kwargs: &'a [(String, Node<'t>)], key: &str) -> Option<&'a Node<'t>> {
    kwargs
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, val)| val)
}

fn indent_of<'s>(source: &'s str, node: &Node<'_>) -> Option<&'s str> {
    let start = node.range().start;
    let line_start = source[..start].rfind('\n').map_or(0, |pos| pos + 1);
    let prefix = &source[line_start..start];
    if prefix.bytes().all(|b| b == b' ' || b == b'\t') {
        Some(prefix)
    } else {
        None
    }
}

fn frame_col_subscript(node: &Node<'_>) -> Option<(String, String)> {
    if node.kind() != "subscript" {
        return None;
    }
    let frame = node.field("value").filter(|v| v.kind() == "identifier")?;
    let col = node.field("subscript")?;
    string_literal(&col)?;
    Some((frame.text().into_owned(), col.text().into_owned()))
}

fn matplotlib_to_plotly(matched: &Node<'_>) -> Option<Vec<Replacement>> {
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

fn plotly_minimal_box_ink(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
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

fn plotly_small_bar_to_table(matched: &Node<'_>) -> Option<Vec<Replacement>> {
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
                .and_then(|v| string_literal(v))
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

fn plotly_direct_line_labels(matched: &Node<'_>) -> Option<Vec<Replacement>> {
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
            if let (Some(x), Some(y), Some(name)) = (
                find_kw(&t_kw, "x"),
                find_kw(&t_kw, "y"),
                find_kw(&t_kw, "name"),
            ) {
                annotations.push(
                    format!(
                        ".add_annotation(x={}[ -1 ], y={}[ -1 ], text={}, showarrow=False)",
                        x.text(),
                        y.text(),
                        name.text()
                    )
                    .replace("[ -1 ]", "[-1]"),
                );
            }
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
        let chain = if let (Some(x), Some(y), Some(name)) = (
            find_kw(&t_kw, "x"),
            find_kw(&t_kw, "y"),
            find_kw(&t_kw, "name"),
        ) {
            format!(
                ".update_layout(showlegend=False).add_annotation(x={}[-1], y={}[-1], text={}, showarrow=False)",
                x.text(),
                y.text(),
                name.text()
            )
        } else {
            ".update_layout(showlegend=False)".to_owned()
        };
        return Some(vec![Replacement {
            range: end..end,
            text: chain,
        }]);
    }
    None
}

fn find_walk_forward_sizes<'t>(call: &Node<'t>, cv_expr: &Node<'t>) -> Option<(String, String)> {
    let wf_call = if cv_expr.kind() == "call" {
        cv_expr.clone()
    } else if cv_expr.kind() == "identifier" {
        let name = cv_expr.text();
        let scope = call
            .ancestors()
            .find(|a| matches!(a.kind().as_ref(), "function_definition" | "module"))?;
        let assign = scope.dfs().find(|n| {
            n.kind() == "assignment"
                && n.range().end <= call.range().start
                && n.field("left").is_some_and(|l| l.text() == name)
        })?;
        assign.field("right").filter(|r| r.kind() == "call")?
    } else {
        return None;
    };
    if leaf_name(&wf_call.field("function")?).as_deref() != Some("WalkForward") {
        return None;
    }
    let (pos, kwargs) = split_call_args(&wf_call)?;
    let test_size = find_kw(&kwargs, "test_size")
        .or_else(|| pos.first())?
        .text()
        .into_owned();
    let train_size = find_kw(&kwargs, "train_size")
        .or_else(|| pos.get(1))?
        .text()
        .into_owned();
    Some((train_size, test_size))
}

fn skfolio_grid_to_online(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let (pos, kwargs) = split_call_args(&call)?;
    let estimator = find_kw(&kwargs, "estimator").or_else(|| pos.first())?;
    let param_grid = find_kw(&kwargs, "param_grid").or_else(|| pos.get(1))?;
    let cv_expr = find_kw(&kwargs, "cv")?;
    let (warmup_size, test_size) = find_walk_forward_sizes(&call, cv_expr)?;
    Some(vec![Replacement {
        range: call.range(),
        text: format!(
            "OnlineGridSearch({}, {}, warmup_size={warmup_size}, test_size={test_size})",
            estimator.text(),
            param_grid.text()
        ),
    }])
}

fn sklego_dict_mapper_to_func(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let (pos, kwargs) = split_call_args(&call)?;
    let mapper = find_kw(&kwargs, "mapper").or_else(|| pos.first())?;
    let default = find_kw(&kwargs, "default").or_else(|| pos.get(1));
    let body = match default {
        Some(def) => format!("df.replace({}).fillna({})", mapper.text(), def.text()),
        None => format!("df.replace({})", mapper.text()),
    };
    Some(vec![Replacement {
        range: call.range(),
        text: format!("FunctionTransformer(lambda df: {body})"),
    }])
}

fn numpy_slice_fill_searchsorted(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    if matched.kind() != "for_statement" {
        return None;
    }
    let indent = indent_of(source, matched)?;
    let left = matched.field("left")?;
    let right = matched.field("right").filter(|r| r.kind() == "call")?;
    if leaf_name(&right.field("function")?).as_deref() != Some("zip") {
        return None;
    }
    let left_vars: Vec<Node<'_>> = non_comment_children(&left);
    let [start_var, val_var] = left_vars.as_slice() else {
        return None;
    };
    let (zip_pos, _) = split_call_args(&right)?;
    let [starts_arg, vals_arg] = zip_pos.as_slice() else {
        return None;
    };
    let body = matched.field("body")?;
    let body_stmts = non_comment_children(&body);
    let [stmt] = body_stmts.as_slice() else {
        return None;
    };
    let assign = stmt
        .named_children()
        .next()
        .filter(|n| n.kind() == "assignment")?;
    let lhs = assign.field("left").filter(|l| l.kind() == "subscript")?;
    let out_name = lhs.field("value")?.text().into_owned();
    let slice = lhs.field("subscript")?;
    if slice.text() != format!("{}:", start_var.text()) {
        return None;
    }
    let rhs = assign.field("right")?;
    let vals_expr = if rhs.kind() == "identifier" && rhs.text() == val_var.text() {
        format!("np.asarray({})", vals_arg.text())
    } else if rhs.kind() == "subscript"
        && rhs
            .field("subscript")
            .is_some_and(|s| s.text() == val_var.text())
    {
        let arr = rhs.field("value")?;
        format!(
            "np.asarray({})[np.asarray({})]",
            arr.text(),
            vals_arg.text()
        )
    } else {
        return None;
    };
    let starts_txt = starts_arg.text();
    let lines = [
        format!("order = np.argsort({starts_txt}, kind=\"stable\")"),
        format!("{indent}starts_ord = np.asarray({starts_txt})[order]"),
        format!("{indent}vals_ord = {vals_expr}[order]"),
        format!(
            "{indent}idx = np.searchsorted(starts_ord, np.arange({out_name}.size), side=\"right\") - 1"
        ),
        format!("{indent}{out_name}[idx >= 0] = vals_ord[idx[idx >= 0]]"),
    ];
    Some(vec![Replacement {
        range: matched.range(),
        text: lines.join("\n"),
    }])
}

fn pandas_repeated_reset_index(matched: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    if matched.kind() != "function_definition" {
        return None;
    }
    let body = matched.field("body")?;
    let mut edits = Vec::new();
    let mut gb_vars = Vec::new();
    for node in body.dfs() {
        if node.kind() != "assignment" {
            continue;
        }
        let Some(lhs) = node.field("left").filter(|l| l.kind() == "identifier") else {
            continue;
        };
        let Some(rhs) = node.field("right").filter(|r| r.kind() == "call") else {
            continue;
        };
        if leaf_name(&rhs.field("function")?).as_deref() == Some("groupby")
            && !rhs.text().contains("as_index")
        {
            gb_vars.push((lhs.text().into_owned(), rhs));
        }
    }
    for (var_name, gb_call) in &gb_vars {
        let mut resets = Vec::new();
        for node in body.dfs() {
            if node.kind() != "call" {
                continue;
            }
            let Some(func) = node.field("function").filter(|f| f.kind() == "attribute") else {
                continue;
            };
            if func
                .field("attribute")
                .is_none_or(|a| a.text() != "reset_index")
            {
                continue;
            }
            let Some(obj) = func.field("object") else {
                continue;
            };
            if obj.text().starts_with(&format!("{var_name}."))
                || obj.text().starts_with(&format!("{var_name}["))
            {
                resets.push((obj.range().end..node.range().end, String::new()));
            }
        }
        if !resets.is_empty()
            && let Some(add_as_idx) = insert_kwarg(gb_call, source, "as_index", "False")
        {
            edits.push(add_as_idx);
            for (range, text) in resets {
                edits.push(Replacement { range, text });
            }
        }
    }
    for node in body.dfs() {
        if node.kind() != "call" {
            continue;
        }
        let Some(func) = node.field("function").filter(|f| f.kind() == "attribute") else {
            continue;
        };
        if func
            .field("attribute")
            .is_none_or(|a| a.text() != "reset_index")
        {
            continue;
        }
        let Some(obj) = func.field("object").filter(|o| o.kind() == "call") else {
            continue;
        };
        let Some(inner_fn) = obj.field("function").and_then(|f| leaf_name(&f)) else {
            continue;
        };
        if matches!(inner_fn.as_str(), "sort_values" | "concat")
            && node.text().contains("drop=True")
            && !obj.text().contains("ignore_index")
            && let Some(add_ign) = insert_kwarg(&obj, source, "ignore_index", "True")
        {
            edits.push(add_ign);
            edits.push(Replacement {
                range: obj.range().end..node.range().end,
                text: String::new(),
            });
        }
    }
    if edits.is_empty() {
        return None;
    }
    edits.sort_by_key(|r| (r.range.start, r.range.end));
    if edits.windows(2).any(|w| w[0].range.end > w[1].range.start) {
        return None;
    }
    Some(edits)
}
