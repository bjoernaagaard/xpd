//! Single-file native fixes for `optimize/*`, `harden/*`, and `untangle/default-argument`.

use std::collections::{BTreeSet, HashSet};
use std::ops::Range;

use ast_grep_language::SupportLang;
use xpd_facts::calls::{CallEffect, CallEffects};
use xpd_python::{PyNode, SynField, SynKind, SyntaxView};

use super::algebra::replacements;
use crate::codemod::files::is_valid_python_identifier;
use crate::fix_plan::plan::to_snake_case;
use crate::fix_plan::plan_ops::line_indent;
use crate::fix_safety::Applicability;
use crate::syntax::{Node, Root, python_string_literal, same_node};
use crate::text_edit::Replacement;
use xpd_fix::Draft;
use xpd_fix::rewrite::{RngChoice, RngSource};

/// Builds a native single-file fix for an `optimize/*` finding when a safe/clean AST shape
/// matches. Only a Python file has `effects` and gets a fix.
pub(crate) fn optimize_fix(
    rule: &str,
    root: &Root,
    effects: Option<&CallEffects<'_>>,
    src: &str,
    lines: &[usize],
    spans: &[Range<usize>],
    used_names: &mut BTreeSet<String>,
) -> Option<Draft> {
    let effects = effects?;
    let primary_line = *lines.first()?;
    let replacements = match rule {
        "materialized-for-one" => {
            fix_materialized_for_one(root, effects, src, primary_line, spans)?
        }
        "linear-scan-in-loop" => {
            fix_linear_scan_in_loop(root, src, primary_line, spans, used_names)?
        }
        "loop-invariant-call" => fix_loop_invariant_call(root, effects, src, spans, used_names)?,
        "repeated-call" => {
            fix_repeated_expr(root, effects, src, spans, RepeatKind::Call, used_names)?
        }
        "repeated-mask" => {
            fix_repeated_expr(root, effects, src, spans, RepeatKind::Mask, used_names)?
        }
        _ => return None,
    };
    let edits = replacements.into_iter().map(Into::into);
    Some(Draft::new(Applicability::Unsafe, edits))
}

pub(crate) fn collect_identifiers(root: &Root) -> BTreeSet<String> {
    root.root()
        .dfs()
        .filter(|n| n.kind() == "identifier")
        .map(|n| n.text().into_owned())
        .collect()
}

/// Builds a native single-file fix for a `harden/*` finding when a deterministic rewrite exists.
pub(crate) fn harden_fix(
    rule: &str,
    language: SupportLang,
    root: &Root,
    src: &str,
    line: usize,
) -> Option<Draft> {
    let replacements = match rule {
        "disabled-test" => fix_disabled_test(language, src, line)?,
        "flaky-test-heuristic" if language == SupportLang::Python => {
            fix_flaky_python(root, src, line)?
        }
        _ => return None,
    };
    let edits = replacements.into_iter().map(Into::into);
    Some(Draft::new(Applicability::Unsafe, edits))
}

fn line_range(src: &str, line: usize) -> Option<std::ops::Range<usize>> {
    let target = line.checked_sub(1)?;
    let mut start = 0usize;
    for (idx, part) in src.split_inclusive('\n').enumerate() {
        if idx == target {
            return Some(start..start + part.len());
        }
        start += part.len();
    }
    None
}

fn fix_materialized_for_one(
    root: &Root,
    effects: &CallEffects<'_>,
    src: &str,
    line: usize,
    spans: &[Range<usize>],
) -> Option<Vec<Replacement>> {
    if let Some(span) = spans.first()
        && let Some(node) = root.root().dfs().find(|n| n.range() == *span)
    {
        if node.kind() == "subscript"
            && let Some(rep) = rewrite_subscript_for_one(&node)
        {
            return Some(vec![rep]);
        }
        if node.kind() == "call"
            && let Some(rep) = rewrite_sort_values_head(&node, effects)
        {
            return Some(vec![rep]);
        }
        return None;
    }
    let span = line_range(src, line)?;
    for node in root.root().dfs() {
        if node.range().start < span.start || node.range().start >= span.end {
            continue;
        }
        if node.kind() == "subscript"
            && let Some(rep) = rewrite_subscript_for_one(&node)
        {
            return Some(vec![rep]);
        }
        if node.kind() == "call"
            && let Some(rep) = rewrite_sort_values_head(&node, effects)
        {
            return Some(vec![rep]);
        }
    }
    None
}

fn rewrite_subscript_for_one(sub: &Node<'_>) -> Option<Replacement> {
    let val = sub.field("value").filter(|v| v.kind() == "call")?;
    let idx = sub.field("subscript")?;
    let idx_text = idx.text();
    let is_first = idx_text == "0";
    let is_last = idx_text == "-1";
    if !is_first && !is_last {
        return None;
    }
    let func = val.field("function")?;
    let args = val.field("arguments")?;
    let arg_items: Vec<Node<'_>> = args
        .named_children()
        .filter(|c| c.kind() != "comment")
        .collect();
    if func.kind() == "identifier" && func.text() == "sorted" && arg_items.len() == 1 {
        let op = if is_first { "min" } else { "max" };
        return Some(Replacement {
            range: sub.range(),
            text: format!("{op}({})", arg_items[0].text()),
        });
    }
    if func.kind() == "attribute" {
        let obj = func.field("object")?;
        let attr = func.field("attribute")?;
        let attr_name = attr.text();
        if attr_name == "sort" && arg_items.len() == 1 {
            let op = if is_first { "min" } else { "max" };
            return Some(Replacement {
                range: sub.range(),
                text: format!("{}.{op}({})", obj.text(), arg_items[0].text()),
            });
        }
        if attr_name == "argsort" {
            let op = if is_first { "argmin" } else { "argmax" };
            if arg_items.is_empty() {
                return Some(Replacement {
                    range: sub.range(),
                    text: format!("{}.{op}()", obj.text()),
                });
            }
            if arg_items.len() == 1 {
                return Some(Replacement {
                    range: sub.range(),
                    text: format!("{}.{op}({})", obj.text(), arg_items[0].text()),
                });
            }
        }
        if attr_name == "cumsum" && is_last {
            if arg_items.is_empty() {
                return Some(Replacement {
                    range: sub.range(),
                    text: format!("{}.sum()", obj.text()),
                });
            }
            if arg_items.len() == 1 {
                return Some(Replacement {
                    range: sub.range(),
                    text: format!("{}.sum({})", obj.text(), arg_items[0].text()),
                });
            }
        }
    }
    None
}

fn bool_literal(node: &Node<'_>) -> Option<bool> {
    let mut cur = node.clone();
    while cur.kind() == "parenthesized_expression" {
        let next = cur
            .named_children()
            .find(|child| child.kind() != "comment")?;
        cur = next;
    }
    match cur.kind().as_ref() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn rewrite_sort_values_head(call: &Node<'_>, effects: &CallEffects<'_>) -> Option<Replacement> {
    let func = call.field("function").filter(|f| f.kind() == "attribute")?;
    if func.field("attribute")?.text() != "head" {
        return None;
    }
    let inner = func.field("object").filter(|o| o.kind() == "call")?;
    let inner_fn = inner
        .field("function")
        .filter(|f| f.kind() == "attribute")?;
    if inner_fn.field("attribute")?.text() != "sort_values" {
        return None;
    }
    let df = inner_fn.field("object")?;
    let inner_args = inner
        .field("arguments")
        .filter(|args| args.kind() == "argument_list")?;
    let mut by_expr: Option<String> = None;
    let mut ascending: Option<bool> = None;
    let mut saw_keyword = false;
    for arg in inner_args
        .named_children()
        .filter(|c| c.kind() != "comment")
    {
        match arg.kind().as_ref() {
            "keyword_argument" => {
                saw_keyword = true;
                let name = arg.field("name")?.text();
                let val = arg.field("value")?;
                match name.as_ref() {
                    "by" if by_expr.is_none() => {
                        by_expr = Some(val.text().into_owned());
                    }
                    "ascending" if ascending.is_none() => {
                        ascending = Some(bool_literal(&val)?);
                    }
                    _ => return None,
                }
            }
            "list_splat" | "dictionary_splat" | "generator_expression" => return None,
            _ if !saw_keyword && by_expr.is_none() => {
                by_expr = Some(arg.text().into_owned());
            }
            _ => return None,
        }
    }
    let by = by_expr?;
    let py_call = same_node(effects.root(), call)?;
    let count = xpd_rules::optimize::head_tail_count(py_call.field(SynField::Arguments)?)?;
    if count > xpd_rules::optimize::HEAD_TAIL_MAX {
        return None;
    }
    let method = if ascending.unwrap_or(true) {
        "nsmallest"
    } else {
        "nlargest"
    };
    Some(Replacement {
        range: call.range(),
        text: format!("{}.{method}({count}, {by})", df.text()),
    })
}

fn fix_linear_scan_in_loop(
    root: &Root,
    src: &str,
    line: usize,
    spans: &[Range<usize>],
    used_names: &mut BTreeSet<String>,
) -> Option<Vec<Replacement>> {
    if let Some(span) = spans.first() {
        let node = root
            .root()
            .dfs()
            .find(|n| n.kind() == "comparison_operator" && n.range() == *span)?;
        return rewrite_linear_scan_comparison(&node, src, used_names);
    }
    let span = line_range(src, line)?;
    for node in root.root().dfs() {
        if node.kind() != "comparison_operator"
            || node.range().start < span.start
            || node.range().start >= span.end
        {
            continue;
        }
        if let Some(reps) = rewrite_linear_scan_comparison(&node, src, used_names) {
            return Some(reps);
        }
    }
    None
}

fn is_hashable_literal(node: &Node<'_>) -> bool {
    match node.kind().as_ref() {
        "string" | "concatenated_string" | "integer" | "float" | "true" | "false" | "none" => true,
        "unary_operator" => node
            .named_children()
            .next()
            .is_some_and(|c| matches!(c.kind().as_ref(), "integer" | "float")),
        "tuple" => node
            .named_children()
            .filter(|c| c.kind() != "comment")
            .all(|c| is_hashable_literal(&c)),
        _ => false,
    }
}

fn enclosing_unconditional_for_loop<'t>(node: &Node<'t>) -> Option<Node<'t>> {
    for above in node.ancestors() {
        match above.kind().as_ref() {
            "for_statement" => {
                if in_repeating_header(node, &above) {
                    return None;
                }
                return Some(above);
            }
            "if_statement" => {
                if !above
                    .field("condition")
                    .is_some_and(|cond| within(node, &cond))
                {
                    return None;
                }
            }
            "function_definition"
            | "class_definition"
            | "lambda"
            | "module"
            | "while_statement"
            | "list_comprehension"
            | "dictionary_comprehension"
            | "set_comprehension"
            | "generator_expression"
            | "elif_clause"
            | "else_clause"
            | "conditional_expression"
            | "boolean_operator"
            | "try_statement"
            | "except_clause"
            | "except_group_clause"
            | "with_statement"
            | "match_statement" => return None,
            _ => {}
        }
    }
    None
}

fn rewrite_linear_scan_comparison(
    node: &Node<'_>,
    src: &str,
    used_names: &mut BTreeSet<String>,
) -> Option<Vec<Replacement>> {
    let text = node.text();
    if !text.contains(" in ") {
        return None;
    }
    let children: Vec<Node<'_>> = node.named_children().collect();
    if children.len() != 2 {
        return None;
    }
    let rhs = &children[1];
    if rhs.kind() == "list" {
        let items: Vec<Node<'_>> = rhs
            .named_children()
            .filter(|c| c.kind() != "comment")
            .collect();
        let inner = &src[rhs.range().start + 1..rhs.range().end - 1];
        if !items.is_empty() && !inner.trim().is_empty() && items.iter().all(is_hashable_literal) {
            return Some(vec![Replacement {
                range: rhs.range(),
                text: format!("{{{inner}}}"),
            }]);
        }
    }
    if rhs.kind() == "identifier"
        && let Some(loop_node) = enclosing_unconditional_for_loop(node)
    {
        let var = rhs.text();
        if loop_written_names(&loop_node).contains(var.as_ref()) {
            return None;
        }
        let indent = line_indent(src, loop_node.range().start);
        let set_name = fresh_local(used_names, &format!("{var}_set"));
        return Some(vec![
            Replacement {
                range: loop_node.range().start..loop_node.range().start,
                text: format!("{set_name} = set({var})\n{indent}"),
            },
            Replacement {
                range: rhs.range(),
                text: set_name,
            },
        ]);
    }
    None
}

fn bound_names_before(container: &Node<'_>, limit: usize) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for node in container.dfs() {
        if node.range().start >= limit {
            continue;
        }
        if node.kind() == "identifier"
            && (crate::names::is_bound(&node) || crate::names::is_parameter_name(&node))
        {
            names.insert(node.text().into_owned());
        }
    }
    names
}

fn loop_written_names(loop_node: &Node<'_>) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for node in loop_node.dfs() {
        match node.kind().as_ref() {
            "identifier"
                if crate::names::is_bound(&node) || crate::names::is_parameter_name(&node) =>
            {
                names.insert(node.text().into_owned());
            }
            "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => {
                if let Some(left) = node.field("left")
                    && let Some(root_ident) = crate::python_ast::root_name(&left)
                {
                    names.insert(root_ident);
                }
            }
            "expression_statement" => {
                if let Some(call) = node.child(0).filter(|c| c.kind() == "call")
                    && let Some(func) = call.field("function").filter(|f| f.kind() == "attribute")
                    && let Some(root_ident) = crate::python_ast::root_name(&func)
                {
                    names.insert(root_ident);
                }
            }
            _ => {}
        }
    }
    names
}

/// Whether a name that an expression reads is among `names`.
fn overlaps(read: &HashSet<&str>, names: &BTreeSet<String>) -> bool {
    names.iter().any(|name| read.contains(name.as_str()))
}

fn within(inner: &Node<'_>, outer: &Node<'_>) -> bool {
    let ir = inner.range();
    let or = outer.range();
    or.start <= ir.start && ir.end <= or.end
}

fn in_repeating_header(call: &Node<'_>, repeating: &Node<'_>) -> bool {
    match repeating.kind().as_ref() {
        "for_statement" => repeating
            .field("right")
            .is_some_and(|right| within(call, &right)),
        "list_comprehension"
        | "dictionary_comprehension"
        | "set_comprehension"
        | "generator_expression" => repeating
            .children()
            .find(|child| child.kind() == "for_in_clause")
            .and_then(|clause| clause.field("right"))
            .is_some_and(|iter| within(call, &iter)),
        _ => false,
    }
}

fn outermost_invariant_loop<'t>(
    call: &Node<'t>,
    read: &HashSet<&str>,
    defined: Option<&Range<usize>>,
) -> Option<Node<'t>> {
    let mut best: Option<Node<'t>> = None;
    for above in call.ancestors() {
        match above.kind().as_ref() {
            "function_definition"
            | "class_definition"
            | "lambda"
            | "module"
            | "while_statement" => break,
            "if_statement"
            | "if_clause"
            | "elif_clause"
            | "else_clause"
            | "conditional_expression"
            | "try_statement"
            | "except_clause"
            | "except_group_clause"
            | "with_statement"
            | "match_statement"
            | "boolean_operator" => {
                best.as_ref()?;
                break;
            }
            "for_statement"
            | "list_comprehension"
            | "dictionary_comprehension"
            | "set_comprehension"
            | "generator_expression" => {
                if in_repeating_header(call, &above) {
                    continue;
                }
                let written = loop_written_names(&above);
                let defined_inside = defined.is_some_and(|def| {
                    above.range().start <= def.start && def.end <= above.range().end
                });
                if defined_inside || overlaps(read, &written) {
                    break;
                }
                best = Some(above);
            }
            _ => {}
        }
    }
    best
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HoistSite {
    ForIterable,
    General,
}

fn hoist_site(call: &Node<'_>) -> HoistSite {
    if call.parent().is_some_and(|p| {
        p.kind() == "for_statement" && p.field("right").is_some_and(|r| r.range() == call.range())
    }) {
        HoistSite::ForIterable
    } else {
        HoistSite::General
    }
}

/// Whether computing `call` once instead of at each place keeps the program the same, as
/// [`CallEffects`] judge it. `sorted` builds a list that a caller could change, so it is
/// hoisted only as the iterable of a `for` loop, which only reads it.
fn is_safe_auto_hoist<'t>(effects: &CallEffects<'t>, call: PyNode<'t>, site: HoistSite) -> bool {
    let sorted = (call.field(SynField::Function)).is_some_and(|function| {
        function.kind() == SynKind::Identifier && function.text() == "sorted"
    });
    if sorted {
        return site == HoistSite::ForIterable && effects.parts(call) == CallEffect::Pure;
    }
    effects.call(call) == CallEffect::Pure
}

fn fix_loop_invariant_call(
    root: &Root,
    effects: &CallEffects<'_>,
    src: &str,
    spans: &[Range<usize>],
    used_names: &mut BTreeSet<String>,
) -> Option<Vec<Replacement>> {
    let span = spans.first()?;
    let call = root
        .root()
        .dfs()
        .find(|n| n.kind() == "call" && n.range() == *span)?;
    let judged = same_node(effects.root(), &call)?;
    if !is_safe_auto_hoist(effects, judged, hoist_site(&call)) {
        return None;
    }
    let read = effects.reads(judged);
    let defined = effects.local_definition(judged);
    let repeating = outermost_invariant_loop(&call, &read, defined.as_ref())?;
    let anchor = if repeating.kind() == "for_statement" {
        repeating
    } else {
        let block = repeating.ancestors().find(|a| a.kind() == "block")?;
        let stmt = repeating
            .ancestors()
            .find(|a| a.parent().is_some_and(|p| p.node_id() == block.node_id()))?;
        if overlaps(&read, &bound_names_before(&stmt, call.range().start)) {
            return None;
        }
        stmt
    };
    let indent = line_indent(src, anchor.range().start);
    let var = fresh_local(used_names, &hoisted_name(&call));
    let raw_expr = &src[call.range()];
    Some(vec![
        Replacement {
            range: anchor.range().start..anchor.range().start,
            text: format!("{var} = {raw_expr}\n{indent}"),
        },
        Replacement {
            range: call.range(),
            text: var,
        },
    ])
}

#[derive(Clone, Copy)]
enum RepeatKind {
    Call,
    Mask,
}

fn fix_repeated_expr(
    root: &Root,
    effects: &CallEffects<'_>,
    src: &str,
    spans: &[Range<usize>],
    kind: RepeatKind,
    used_names: &mut BTreeSet<String>,
) -> Option<Vec<Replacement>> {
    if spans.len() < 2 {
        return None;
    }
    let mut hits: Vec<Node<'_>> = Vec::with_capacity(spans.len());
    for span in spans {
        let node = root.root().dfs().find(|n| {
            n.range() == *span
                && match kind {
                    RepeatKind::Call => n.kind() == "call",
                    RepeatKind::Mask => matches!(
                        n.kind().as_ref(),
                        "subscript" | "comparison_operator" | "boolean_operator"
                    ),
                }
        })?;
        hits.push(node);
    }
    hits.sort_by_key(|n| n.range().start);
    hits.dedup_by_key(|n| n.range().start);
    if hits.len() < 2 {
        return None;
    }
    let judged = same_node(effects.root(), &hits[0])?;
    if matches!(kind, RepeatKind::Call) && !is_safe_auto_hoist(effects, judged, HoistSite::General)
    {
        return None;
    }
    let common_block = hits[0]
        .ancestors()
        .filter(|a| a.kind() == "block")
        .find(|block| {
            let br = block.range();
            hits.iter()
                .all(|h| br.start <= h.range().start && h.range().end <= br.end)
        })?;
    let first_stmt = hits[0].ancestors().find(|a| {
        a.parent()
            .is_some_and(|p| p.node_id() == common_block.node_id())
    })?;
    if hits[0]
        .ancestors()
        .take_while(|a| a.node_id() != common_block.node_id())
        .any(|a| {
            matches!(
                a.kind().as_ref(),
                "if_statement"
                    | "elif_clause"
                    | "else_clause"
                    | "try_statement"
                    | "except_clause"
                    | "except_group_clause"
                    | "conditional_expression"
                    | "boolean_operator"
                    | "for_statement"
                    | "while_statement"
                    | "lambda"
            )
        })
    {
        return None;
    }
    if overlaps(
        &effects.reads(judged),
        &bound_names_before(&first_stmt, hits[0].range().start),
    ) {
        return None;
    }
    let indent = line_indent(src, first_stmt.range().start);
    let var = fresh_local(used_names, &hoisted_name(&hits[0]));
    let raw_expr = &src[hits[0].range()];
    let rhs = if raw_expr.contains('\n')
        && matches!(
            hits[0].kind().as_ref(),
            "comparison_operator" | "boolean_operator"
        ) {
        format!("({raw_expr})")
    } else {
        raw_expr.to_owned()
    };
    let mut edits = vec![Replacement {
        range: first_stmt.range().start..first_stmt.range().start,
        text: format!("{var} = {rhs}\n{indent}"),
    }];
    let mut seen = BTreeSet::new();
    for hit in hits {
        if seen.insert(hit.range().start) {
            edits.push(Replacement {
                range: hit.range(),
                text: var.clone(),
            });
        }
    }
    Some(edits)
}

fn fix_disabled_test(language: SupportLang, src: &str, line: usize) -> Option<Vec<Replacement>> {
    let span = line_range(src, line)?;
    let line_text = &src[span.clone()];
    if matches!(
        language,
        SupportLang::JavaScript | SupportLang::TypeScript | SupportLang::Tsx
    ) {
        for (bad, good) in [
            ("test.skip(", "test("),
            ("it.skip(", "it("),
            ("describe.skip(", "describe("),
            ("test.only(", "test("),
            ("it.only(", "it("),
            ("describe.only(", "describe("),
            ("xit(", "it("),
            ("fit(", "it("),
            ("xdescribe(", "describe("),
            ("fdescribe(", "describe("),
        ] {
            if let Some(pos) = line_text.find(bad) {
                let start = span.start + pos;
                return Some(vec![Replacement {
                    range: start..start + bad.len(),
                    text: good.to_owned(),
                }]);
            }
        }
    }
    if language == SupportLang::Rust && line_text.trim_start().starts_with("#[ignore") {
        return Some(vec![Replacement {
            range: span,
            text: String::new(),
        }]);
    }
    if language == SupportLang::Go
        && (line_text.contains(".Skip(")
            || line_text.contains(".SkipNow()")
            || line_text.contains(".Skipf("))
    {
        return Some(vec![Replacement {
            range: span,
            text: String::new(),
        }]);
    }
    None
}

fn fix_flaky_python(root: &Root, src: &str, line: usize) -> Option<Vec<Replacement>> {
    let span = line_range(src, line)?;
    for node in root.root().dfs() {
        if node.range().start < span.start || node.range().start >= span.end {
            continue;
        }
        if node.kind() == "decorator" {
            let txt = node.text();
            if txt.contains("flaky")
                || txt.contains("rerun")
                || txt.contains("retry")
                || txt.contains("backoff")
            {
                return Some(vec![Replacement {
                    range: span,
                    text: String::new(),
                }]);
            }
        }
        if node.kind() == "call"
            && let Some(func) = node.field("function")
            && let Some(args) = node.field("arguments")
        {
            if args.named_children().next().is_none() {
                let ftext = func.text();
                if ftext.ends_with("Random")
                    || ftext.ends_with("default_rng")
                    || ftext.ends_with("RandomState")
                {
                    let close = args.range().end.checked_sub(1)?;
                    return Some(vec![Replacement {
                        range: close..close,
                        text: "0".to_owned(),
                    }]);
                }
            }
            let mut used = collect_identifiers(root);
            let var = fresh_local(&mut used, "rng");
            let view = SyntaxView::parse(src);
            let choice = RngChoice {
                source: RngSource::Local,
                seed: "0",
                name: &var,
            };
            if let Some(edits) =
                same_node(view.root(src), &node).and_then(|node| choice.edits(node))
            {
                return Some(replacements(&edits));
            }
        }
    }
    None
}

/// Builtins a `get_<name>()` getter must not shadow when it loses its prefix.
pub(super) const SHADOWED_BUILTINS: &[&str] = &[
    "abs",
    "all",
    "any",
    "ascii",
    "bin",
    "bool",
    "bytearray",
    "bytes",
    "callable",
    "chr",
    "classmethod",
    "compile",
    "complex",
    "delattr",
    "dict",
    "dir",
    "divmod",
    "enumerate",
    "eval",
    "exec",
    "filter",
    "float",
    "format",
    "frozenset",
    "getattr",
    "globals",
    "hasattr",
    "hash",
    "help",
    "hex",
    "id",
    "input",
    "int",
    "isinstance",
    "issubclass",
    "iter",
    "len",
    "list",
    "locals",
    "map",
    "max",
    "memoryview",
    "min",
    "next",
    "object",
    "oct",
    "open",
    "ord",
    "pow",
    "print",
    "property",
    "range",
    "repr",
    "reversed",
    "round",
    "set",
    "setattr",
    "slice",
    "sorted",
    "staticmethod",
    "str",
    "sum",
    "super",
    "tuple",
    "type",
    "vars",
    "zip",
];

/// Names the local that a hoisting fix introduces after the expression it holds:
/// `page_range(pages)` -> `page_range_result`, `get_config()` -> `config`,
/// `frame["a"] > 1` -> `a_mask`, `frame[frame["a"] > 1]` -> `frame_where_a`.
fn hoisted_name(expr: &Node<'_>) -> String {
    match expr.kind().as_ref() {
        "call" => expr
            .field("function")
            .as_ref()
            .and_then(expression_word)
            .map_or_else(
                || "call_result".to_owned(),
                |callee| {
                    callee
                        .strip_prefix("get_")
                        .filter(|rest| {
                            is_valid_python_identifier(rest) && !SHADOWED_BUILTINS.contains(rest)
                        })
                        .map_or_else(|| format!("{callee}_result"), str::to_owned)
                },
            ),
        "comparison_operator" | "boolean_operator" => {
            compared_word(expr).map_or_else(|| "mask".to_owned(), |word| format!("{word}_mask"))
        }
        "subscript" => {
            let base = expr.field("value").as_ref().and_then(expression_word);
            let key = expr.field("subscript").as_ref().and_then(compared_word);
            match (base, key) {
                (Some(base), Some(key)) => format!("{base}_where_{key}"),
                (Some(base), None) => format!("{base}_subset"),
                (None, Some(key)) => format!("{key}_subset"),
                (None, None) => "subset".to_owned(),
            }
        }
        "parenthesized_expression" => expr
            .children()
            .find(Node::is_named)
            .map_or_else(|| "value".to_owned(), |inner| hoisted_name(&inner)),
        _ => "value".to_owned(),
    }
}

/// The word a name, attribute or string-keyed subscript contributes to a local's name.
pub(super) fn expression_word(node: &Node<'_>) -> Option<String> {
    let raw = match node.kind().as_ref() {
        "identifier" => node.text().into_owned(),
        "attribute" => node.field("attribute")?.text().into_owned(),
        "subscript" => python_string_literal(&node.field("subscript")?)?,
        "call" => return expression_word(&node.field("function")?),
        _ => return None,
    };
    identifier_word(&raw)
}

/// The left operand a mask compares, as in `frame["a"] > 1` -> `a` or `(x > 0) & (y < 1)` -> `x`.
fn compared_word(node: &Node<'_>) -> Option<String> {
    match node.kind().as_ref() {
        "comparison_operator"
        | "boolean_operator"
        | "binary_operator"
        | "unary_operator"
        | "not_operator"
        | "parenthesized_expression" => compared_word(&node.children().find(Node::is_named)?),
        _ => expression_word(node),
    }
}

/// Turns arbitrary text into a lowercase identifier word, or `None` when nothing usable remains.
pub(super) fn identifier_word(raw: &str) -> Option<String> {
    let snake = to_snake_case(raw);
    let mut word = String::with_capacity(snake.len());
    for ch in snake.chars() {
        let ch = if ch.is_ascii_alphanumeric() { ch } else { '_' };
        if !(ch == '_' && (word.is_empty() || word.ends_with('_'))) {
            word.push(ch);
        }
    }
    let word = word.trim_end_matches('_').to_owned();
    (!word.is_empty() && !word.starts_with(|c: char| c.is_ascii_digit())).then_some(word)
}

fn fresh_local(used: &mut BTreeSet<String>, base: &str) -> String {
    if used.insert(base.to_owned()) {
        return base.to_owned();
    }
    let mut idx = 1usize;
    loop {
        let candidate = format!("{base}_{idx}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        idx += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::{accepts_python_rewrite, parse};
    use xpd_python::SyntaxView;

    fn apply_materialized_fix(src: &str) -> Option<String> {
        let root = parse(src);
        let view = SyntaxView::parse(src);
        assert_eq!(view.error_count(), 0, "{src}");
        let effects = CallEffects::of(view.root(src));
        let findings = xpd_rules::optimize::findings(&effects);
        let finding = findings
            .into_iter()
            .find(|item| item.rule == "materialized-for-one")
            .unwrap_or_else(|| panic!("expected materialized-for-one finding for:\n{src}"));
        let mut used_names = collect_identifiers(&root);
        let fix = optimize_fix(
            finding.rule,
            &root,
            Some(&effects),
            src,
            &finding.lines,
            &finding.spans,
            &mut used_names,
        )?;
        let source = xpd_fix::FileSource::python(view.root(src));
        let fix = xpd_fix::FileFix::new(&source, fix, xpd_fix::Consent::None).expect("checked fix");
        Some(fix.apply(src))
    }

    fn direct_sort_values_head(src: &str) -> Option<Replacement> {
        let root = parse(src);
        let view = SyntaxView::parse(src);
        let effects = CallEffects::of(view.root(src));
        let outer = root
            .root()
            .dfs()
            .find(|node| node.kind() == "call")
            .expect("outer call");
        rewrite_sort_values_head(&outer, &effects)
    }

    #[test]
    fn sort_values_head_rewrites_literal_count_and_direction() {
        for (source, expected) in [
            (
                "def f(df):\n    return df.sort_values(\"x\").head()\n",
                "def f(df):\n    return df.nsmallest(5, \"x\")\n",
            ),
            (
                "def f(df):\n    return df.sort_values(\"x\").head(2)\n",
                "def f(df):\n    return df.nsmallest(2, \"x\")\n",
            ),
            (
                "def f(df):\n    return df.sort_values(\"x\").head(n=2)\n",
                "def f(df):\n    return df.nsmallest(2, \"x\")\n",
            ),
            (
                "def f(df):\n    return df.sort_values(by=\"x\", ascending=False).head(n=2)\n",
                "def f(df):\n    return df.nlargest(2, \"x\")\n",
            ),
            (
                "def f(df):\n    return df.sort_values(\"x\", ascending=(True)).head((1_0))\n",
                "def f(df):\n    return df.nsmallest(10, \"x\")\n",
            ),
        ] {
            let rewritten = apply_materialized_fix(source).expect("expected rewrite");
            assert_eq!(rewritten, expected, "{source}");
            assert!(
                accepts_python_rewrite(source, &rewritten),
                "rewrite must remain valid Python: {rewritten}"
            );
        }
    }

    #[test]
    fn sort_values_tail_rewrites_are_declined() {
        for source in [
            "def f(df):\n    return df.sort_values(\"x\").tail(2)\n",
            "def f(df):\n    return df.sort_values(\"x\", ascending=False).tail(2)\n",
            "def f(df):\n    return df.sort_values(\"x\").tail(1)\n",
            "def f(df):\n    return df.sort_values(\"x\", ascending=False).tail(1)\n",
            "def f(df):\n    return df.sort_values(\"x\").tail()\n",
            "def f(df):\n    return df.sort_values(\"x\").tail(n=2)\n",
        ] {
            assert!(
                apply_materialized_fix(source).is_none(),
                "tail rewrite must be declined: {source}"
            );
        }
    }

    #[test]
    fn sort_values_head_declines_nonliteral_direction_and_unsupported_shapes() {
        for source in [
            "def f(df, asc):\n    return df.sort_values(\"x\", ascending=asc).head(2)\n",
            "def f(df):\n    return df.sort_values([\"a\", \"b\"], ascending=[True, False]).head(2)\n",
            "def f(df):\n    return df.sort_values(\"x\", ascending=0).head(2)\n",
            "def f(df):\n    return df.sort_values(\"x\", na_position=\"first\").head(2)\n",
            "def f(df):\n    return df.sort_values(\"x\", key=abs).head(2)\n",
            "def f(df, cols):\n    return df.sort_values(*cols).head(2)\n",
            "def f(df, kw):\n    return df.sort_values(**kw).head(2)\n",
            "def f(df):\n    return df.sort_values(\"x\", by=\"y\").head(2)\n",
            "def f(df, cols):\n    return df.sort_values(c for c in cols).head(2)\n",
            "def f(s):\n    return s.sort_values().head(2)\n",
        ] {
            assert!(
                apply_materialized_fix(source).is_none(),
                "unsafe sort_values().head() shape must be declined: {source}"
            );
        }

        for source in [
            "def f(df):\n    return df.sort_values(\"x\", ascending=True, ascending=False).head(2)\n",
            "def f(df, n):\n    return df.sort_values(\"x\").head(n)\n",
            "def f(df):\n    return df.sort_values(\"x\").head(-2)\n",
            "def f(df):\n    return df.sort_values(\"x\").head(k=2)\n",
            "def f(df):\n    return df.sort_values(\"x\").head(2, 3)\n",
            "def f(df):\n    return df.sort_values(\"x\").head(100)\n",
        ] {
            assert!(
                direct_sort_values_head(source).is_none(),
                "direct rewrite_sort_values_head must reject: {source}"
            );
        }
    }
}
