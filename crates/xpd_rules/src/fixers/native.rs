//! Single-file fixes for Python optimization and test hardening rules.

use std::collections::{BTreeSet, HashSet};
use std::ops::Range;

use xpd_facts::calls::{CallEffect, CallEffects};
use xpd_fix::edit::{delete, insert, line_indent, replace};
use xpd_fix::rewrite::{RngChoice, RngSource};
use xpd_fix::{Draft, Edit};
use xpd_python::query::{is_bound, is_parameter_name, python_string_literal, root_name};
use xpd_python::{PyNode, SynField, SynKind};
use xpd_rule_ir::Applicability;

use super::common::non_comment_children;
use crate::optimize::{HEAD_TAIL_MAX, head_tail_count};

/// Builds an unsafe fix for an optimization finding in the file analyzed by `effects`.
pub fn optimize_fix(
    rule: &str,
    effects: &CallEffects<'_>,
    lines: &[usize],
    spans: &[Range<usize>],
    used_names: &mut BTreeSet<String>,
) -> Option<Draft> {
    let root = effects.root();
    let primary_line = *lines.first()?;
    let edits = match rule {
        "materialized-for-one" => vec![fix_materialized_for_one(root, primary_line, spans)?],
        "linear-scan-in-loop" => fix_linear_scan_in_loop(root, primary_line, spans, used_names)?,
        "loop-invariant-call" => fix_loop_invariant_call(effects, spans, used_names)?,
        "repeated-call" => fix_repeated_expr(effects, spans, RepeatKind::Call, used_names)?,
        "repeated-mask" => fix_repeated_expr(effects, spans, RepeatKind::Mask, used_names)?,
        _ => return None,
    };
    Some(Draft::new(Applicability::Unsafe, edits))
}

/// The names already in use before a batch of fixes introduces locals.
pub fn collect_identifiers(root: PyNode<'_>) -> BTreeSet<String> {
    root.dfs()
        .filter(|n| n.kind() == SynKind::Identifier)
        .map(|n| n.text().to_owned())
        .collect()
}

fn line_range(src: &str, line: usize) -> Option<Range<usize>> {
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

fn fix_materialized_for_one(root: PyNode<'_>, line: usize, spans: &[Range<usize>]) -> Option<Edit> {
    let rewrite = |node: PyNode<'_>| match node.kind() {
        SynKind::Subscript => rewrite_subscript_for_one(node),
        SynKind::Call => rewrite_sort_values_head(node),
        _ => None,
    };
    if let Some(span) = spans.first()
        && let Some(node) = root.spanning(span).next()
    {
        return rewrite(node);
    }
    root.within(&line_range(root.source(), line)?)
        .find_map(rewrite)
}

fn rewrite_subscript_for_one(sub: PyNode<'_>) -> Option<Edit> {
    let val = sub
        .field(SynField::Value)
        .filter(|v| v.kind() == SynKind::Call)?;
    let idx = sub.field(SynField::Subscript)?;
    let idx_text = idx.text();
    let is_first = idx_text == "0";
    let is_last = idx_text == "-1";
    if !is_first && !is_last {
        return None;
    }
    let func = val.field(SynField::Function)?;
    let args = val.field(SynField::Arguments)?;
    let arg_items = non_comment_children(args);
    if func.kind() == SynKind::Identifier && func.text() == "sorted" && arg_items.len() == 1 {
        let op = if is_first { "min" } else { "max" };
        return Some(replace(
            sub.range(),
            format!("{op}({})", arg_items[0].text()),
        ));
    }
    if func.kind() == SynKind::Attribute {
        let obj = func.field(SynField::Object)?;
        let attr = func.field(SynField::Attribute)?;
        let attr_name = attr.text();
        if attr_name == "sort" && arg_items.len() == 1 {
            let op = if is_first { "min" } else { "max" };
            return Some(replace(
                sub.range(),
                format!("{}.{op}({})", obj.text(), arg_items[0].text()),
            ));
        }
        if attr_name == "argsort" {
            let op = if is_first { "argmin" } else { "argmax" };
            if arg_items.is_empty() {
                return Some(replace(sub.range(), format!("{}.{op}()", obj.text())));
            }
            if arg_items.len() == 1 {
                return Some(replace(
                    sub.range(),
                    format!("{}.{op}({})", obj.text(), arg_items[0].text()),
                ));
            }
        }
        if attr_name == "cumsum" && is_last {
            if arg_items.is_empty() {
                return Some(replace(sub.range(), format!("{}.sum()", obj.text())));
            }
            if arg_items.len() == 1 {
                return Some(replace(
                    sub.range(),
                    format!("{}.sum({})", obj.text(), arg_items[0].text()),
                ));
            }
        }
    }
    None
}

fn bool_literal(node: PyNode<'_>) -> Option<bool> {
    let mut cur = node;
    while cur.kind() == SynKind::ParenthesizedExpression {
        let next = cur
            .named_children()
            .find(|child| child.kind() != SynKind::Comment)?;
        cur = next;
    }
    match cur.kind() {
        SynKind::True => Some(true),
        SynKind::False => Some(false),
        _ => None,
    }
}

fn rewrite_sort_values_head(call: PyNode<'_>) -> Option<Edit> {
    let func = call
        .field(SynField::Function)
        .filter(|f| f.kind() == SynKind::Attribute)?;
    if func.field(SynField::Attribute)?.text() != "head" {
        return None;
    }
    let inner = func
        .field(SynField::Object)
        .filter(|o| o.kind() == SynKind::Call)?;
    let inner_fn = inner
        .field(SynField::Function)
        .filter(|f| f.kind() == SynKind::Attribute)?;
    if inner_fn.field(SynField::Attribute)?.text() != "sort_values" {
        return None;
    }
    let df = inner_fn.field(SynField::Object)?;
    let inner_args = inner
        .field(SynField::Arguments)
        .filter(|args| args.kind() == SynKind::ArgumentList)?;
    let mut by_expr: Option<&str> = None;
    let mut ascending: Option<bool> = None;
    let mut saw_keyword = false;
    for arg in inner_args
        .named_children()
        .filter(|c| c.kind() != SynKind::Comment)
    {
        match arg.kind() {
            SynKind::KeywordArgument => {
                saw_keyword = true;
                let name = arg.field(SynField::Name)?.text();
                let val = arg.field(SynField::Value)?;
                match name {
                    "by" if by_expr.is_none() => {
                        by_expr = Some(val.text());
                    }
                    "ascending" if ascending.is_none() => {
                        ascending = Some(bool_literal(val)?);
                    }
                    _ => return None,
                }
            }
            SynKind::ListSplat | SynKind::DictionarySplat | SynKind::GeneratorExpression => {
                return None;
            }
            _ if !saw_keyword && by_expr.is_none() => {
                by_expr = Some(arg.text());
            }
            _ => return None,
        }
    }
    let by = by_expr?;
    let count = head_tail_count(call.field(SynField::Arguments)?)?;
    if count > HEAD_TAIL_MAX {
        return None;
    }
    let method = if ascending.unwrap_or(true) {
        "nsmallest"
    } else {
        "nlargest"
    };
    Some(replace(
        call.range(),
        format!("{}.{method}({count}, {by})", df.text()),
    ))
}

fn fix_linear_scan_in_loop(
    root: PyNode<'_>,
    line: usize,
    spans: &[Range<usize>],
    used_names: &mut BTreeSet<String>,
) -> Option<Vec<Edit>> {
    if let Some(span) = spans.first() {
        let node = root.find(SynKind::ComparisonOperator, span)?;
        return rewrite_linear_scan_comparison(node, used_names);
    }
    root.within(&line_range(root.source(), line)?)
        .filter(|node| node.kind() == SynKind::ComparisonOperator)
        .find_map(|node| rewrite_linear_scan_comparison(node, used_names))
}

fn is_hashable_literal(node: PyNode<'_>) -> bool {
    match node.kind() {
        SynKind::String
        | SynKind::ConcatenatedString
        | SynKind::Integer
        | SynKind::Float
        | SynKind::True
        | SynKind::False
        | SynKind::NoneLiteral => true,
        SynKind::UnaryOperator => node
            .named_children()
            .next()
            .is_some_and(|c| matches!(c.kind(), SynKind::Integer | SynKind::Float)),
        SynKind::Tuple => node
            .named_children()
            .filter(|c| c.kind() != SynKind::Comment)
            .all(is_hashable_literal),
        _ => false,
    }
}

fn enclosing_unconditional_for_loop(node: PyNode<'_>) -> Option<PyNode<'_>> {
    for above in node.ancestors() {
        match above.kind() {
            SynKind::ForStatement => {
                if in_repeating_header(node, above) {
                    return None;
                }
                return Some(above);
            }
            SynKind::IfStatement => {
                if !above
                    .field(SynField::Condition)
                    .is_some_and(|cond| cond.holds(node))
                {
                    return None;
                }
            }
            SynKind::FunctionDefinition
            | SynKind::ClassDefinition
            | SynKind::Lambda
            | SynKind::Module
            | SynKind::WhileStatement
            | SynKind::ListComprehension
            | SynKind::DictionaryComprehension
            | SynKind::SetComprehension
            | SynKind::GeneratorExpression
            | SynKind::ElifClause
            | SynKind::ElseClause
            | SynKind::ConditionalExpression
            | SynKind::BooleanOperator
            | SynKind::TryStatement
            | SynKind::ExceptClause
            | SynKind::WithStatement
            | SynKind::MatchStatement => return None,
            _ => {}
        }
    }
    None
}

fn rewrite_linear_scan_comparison(
    node: PyNode<'_>,
    used_names: &mut BTreeSet<String>,
) -> Option<Vec<Edit>> {
    let src = node.source();
    let text = node.text();
    if !text.contains(" in ") {
        return None;
    }
    let children: Vec<PyNode<'_>> = node.named_children().collect();
    if children.len() != 2 {
        return None;
    }
    let rhs = children[1];
    if rhs.kind() == SynKind::List {
        let items = non_comment_children(rhs);
        let inner = &src[rhs.range().start + 1..rhs.range().end - 1];
        if !items.is_empty()
            && !inner.trim().is_empty()
            && items.into_iter().all(is_hashable_literal)
        {
            return Some(vec![replace(rhs.range(), format!("{{{inner}}}"))]);
        }
    }
    if rhs.kind() == SynKind::Identifier
        && let Some(loop_node) = enclosing_unconditional_for_loop(node)
    {
        let var = rhs.text();
        if loop_written_names(loop_node).contains(var) {
            return None;
        }
        let indent = line_indent(src, loop_node.range().start);
        let set_name = fresh_local(used_names, &format!("{var}_set"));
        return Some(vec![
            insert(
                loop_node.range().start,
                format!("{set_name} = set({var})\n{indent}"),
            ),
            replace(rhs.range(), set_name),
        ]);
    }
    None
}

fn bound_names_before(container: PyNode<'_>, limit: usize) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for node in container.dfs() {
        if node.range().start >= limit {
            continue;
        }
        if node.kind() == SynKind::Identifier && (is_bound(node) || is_parameter_name(node)) {
            names.insert(node.text().to_owned());
        }
    }
    names
}

fn loop_written_names(loop_node: PyNode<'_>) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for node in loop_node.dfs() {
        match node.kind() {
            SynKind::Identifier if is_bound(node) || is_parameter_name(node) => {
                names.insert(node.text().to_owned());
            }
            SynKind::Assignment
            | SynKind::AugmentedAssignment
            | SynKind::ForStatement
            | SynKind::ForInClause => {
                if let Some(left) = node.field(SynField::Left)
                    && let Some(root_ident) = root_name(left)
                {
                    names.insert(root_ident.to_owned());
                }
            }
            SynKind::ExpressionStatement => {
                if let Some(call) = node.child(0).filter(|c| c.kind() == SynKind::Call)
                    && let Some(func) = call
                        .field(SynField::Function)
                        .filter(|f| f.kind() == SynKind::Attribute)
                    && let Some(root_ident) = root_name(func)
                {
                    names.insert(root_ident.to_owned());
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

fn in_repeating_header(call: PyNode<'_>, repeating: PyNode<'_>) -> bool {
    match repeating.kind() {
        SynKind::ForStatement => repeating
            .field(SynField::Right)
            .is_some_and(|right| right.holds(call)),
        SynKind::ListComprehension
        | SynKind::DictionaryComprehension
        | SynKind::SetComprehension
        | SynKind::GeneratorExpression => repeating
            .children()
            .find(|child| child.kind() == SynKind::ForInClause)
            .and_then(|clause| clause.field(SynField::Right))
            .is_some_and(|iter| iter.holds(call)),
        _ => false,
    }
}

fn outermost_invariant_loop<'t>(
    call: PyNode<'t>,
    read: &HashSet<&str>,
    defined: Option<&Range<usize>>,
) -> Option<PyNode<'t>> {
    let mut best: Option<PyNode<'t>> = None;
    for above in call.ancestors() {
        match above.kind() {
            SynKind::FunctionDefinition
            | SynKind::ClassDefinition
            | SynKind::Lambda
            | SynKind::Module
            | SynKind::WhileStatement => break,
            SynKind::IfStatement
            | SynKind::IfClause
            | SynKind::ElifClause
            | SynKind::ElseClause
            | SynKind::ConditionalExpression
            | SynKind::TryStatement
            | SynKind::ExceptClause
            | SynKind::WithStatement
            | SynKind::MatchStatement
            | SynKind::BooleanOperator => {
                best.as_ref()?;
                break;
            }
            SynKind::ForStatement
            | SynKind::ListComprehension
            | SynKind::DictionaryComprehension
            | SynKind::SetComprehension
            | SynKind::GeneratorExpression => {
                if in_repeating_header(call, above) {
                    continue;
                }
                let written = loop_written_names(above);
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

fn hoist_site(call: PyNode<'_>) -> HoistSite {
    if call.parent().is_some_and(|p| {
        p.kind() == SynKind::ForStatement
            && p.field(SynField::Right)
                .is_some_and(|r| r.range() == call.range())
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
    effects: &CallEffects<'_>,
    spans: &[Range<usize>],
    used_names: &mut BTreeSet<String>,
) -> Option<Vec<Edit>> {
    let span = spans.first()?;
    let call = effects.root().find(SynKind::Call, span)?;
    let src = call.source();
    if !is_safe_auto_hoist(effects, call, hoist_site(call)) {
        return None;
    }
    let read = effects.reads(call);
    let defined = effects.local_definition(call);
    let repeating = outermost_invariant_loop(call, &read, defined.as_ref())?;
    let anchor = if repeating.kind() == SynKind::ForStatement {
        repeating
    } else {
        let block = repeating.ancestors().find(|a| a.kind() == SynKind::Block)?;
        let stmt = repeating.ancestors().find(|a| a.parent() == Some(block))?;
        if overlaps(&read, &bound_names_before(stmt, call.range().start)) {
            return None;
        }
        stmt
    };
    let indent = line_indent(src, anchor.range().start);
    let var = fresh_local(used_names, &hoisted_name(call));
    let raw_expr = call.text();
    Some(vec![
        insert(
            anchor.range().start,
            format!("{var} = {raw_expr}\n{indent}"),
        ),
        replace(call.range(), var),
    ])
}

#[derive(Clone, Copy)]
enum RepeatKind {
    Call,
    Mask,
}

fn fix_repeated_expr(
    effects: &CallEffects<'_>,
    spans: &[Range<usize>],
    kind: RepeatKind,
    used_names: &mut BTreeSet<String>,
) -> Option<Vec<Edit>> {
    if spans.len() < 2 {
        return None;
    }
    let mut hits: Vec<PyNode<'_>> = Vec::with_capacity(spans.len());
    for span in spans {
        let node = effects.root().spanning(span).find(|n| match kind {
            RepeatKind::Call => n.kind() == SynKind::Call,
            RepeatKind::Mask => matches!(
                n.kind(),
                SynKind::Subscript | SynKind::ComparisonOperator | SynKind::BooleanOperator
            ),
        })?;
        hits.push(node);
    }
    hits.sort_by_key(|n| n.range().start);
    hits.dedup_by_key(|n| n.range().start);
    if hits.len() < 2 {
        return None;
    }
    let first = hits[0];

    if matches!(kind, RepeatKind::Call) && !is_safe_auto_hoist(effects, first, HoistSite::General) {
        return None;
    }
    let common_block = first
        .ancestors()
        .filter(|a| a.kind() == SynKind::Block)
        .find(|block| hits.iter().all(|hit| block.holds(*hit)))?;
    let first_stmt = first
        .ancestors()
        .find(|a| a.parent() == Some(common_block))?;
    if first
        .ancestors()
        .take_while(|a| *a != common_block)
        .any(|a| {
            matches!(
                a.kind(),
                SynKind::IfStatement
                    | SynKind::ElifClause
                    | SynKind::ElseClause
                    | SynKind::TryStatement
                    | SynKind::ExceptClause
                    | SynKind::ConditionalExpression
                    | SynKind::BooleanOperator
                    | SynKind::ForStatement
                    | SynKind::WhileStatement
                    | SynKind::Lambda
            )
        })
    {
        return None;
    }
    if overlaps(
        &effects.reads(first),
        &bound_names_before(first_stmt, first.range().start),
    ) {
        return None;
    }
    let indent = line_indent(first.source(), first_stmt.range().start);
    let var = fresh_local(used_names, &hoisted_name(first));
    let raw_expr = first.text();
    let rhs = if raw_expr.contains('\n')
        && matches!(
            first.kind(),
            SynKind::ComparisonOperator | SynKind::BooleanOperator
        ) {
        format!("({raw_expr})")
    } else {
        raw_expr.to_owned()
    };
    let mut edits = vec![insert(
        first_stmt.range().start,
        format!("{var} = {rhs}\n{indent}"),
    )];
    edits.extend(hits.into_iter().map(|hit| replace(hit.range(), &var)));
    Some(edits)
}

/// Removes a retry decorator or supplies a deterministic random seed on a flagged line.
pub fn harden_python_flaky(root: PyNode<'_>, line: usize) -> Option<Draft> {
    let span = line_range(root.source(), line)?;
    for node in root.within(&span) {
        if node.kind() == SynKind::Decorator {
            let txt = node.text();
            if txt.contains("flaky")
                || txt.contains("rerun")
                || txt.contains("retry")
                || txt.contains("backoff")
            {
                return Some(Draft::new(Applicability::Unsafe, [delete(span.clone())]));
            }
        }
        if node.kind() == SynKind::Call
            && let Some(func) = node.field(SynField::Function)
            && let Some(args) = node.field(SynField::Arguments)
        {
            if args.named_children().next().is_none() {
                let ftext = func.text();
                if ftext.ends_with("Random")
                    || ftext.ends_with("default_rng")
                    || ftext.ends_with("RandomState")
                {
                    let close = args.range().end.checked_sub(1)?;
                    return Some(Draft::new(Applicability::Unsafe, [insert(close, "0")]));
                }
            }
            let mut used = collect_identifiers(root);
            let var = fresh_local(&mut used, "rng");
            let choice = RngChoice {
                source: RngSource::Local,
                seed: "0",
                name: &var,
            };
            if let Some(edits) = choice.edits(node) {
                return Some(Draft::new(Applicability::Unsafe, edits));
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
fn hoisted_name(expr: PyNode<'_>) -> String {
    match expr.kind() {
        SynKind::Call => expr
            .field(SynField::Function)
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
        SynKind::ComparisonOperator | SynKind::BooleanOperator => {
            compared_word(expr).map_or_else(|| "mask".to_owned(), |word| format!("{word}_mask"))
        }
        SynKind::Subscript => {
            let base = expr.field(SynField::Value).and_then(expression_word);
            let key = expr.field(SynField::Subscript).and_then(compared_word);
            match (base, key) {
                (Some(base), Some(key)) => format!("{base}_where_{key}"),
                (Some(base), None) => format!("{base}_subset"),
                (None, Some(key)) => format!("{key}_subset"),
                (None, None) => "subset".to_owned(),
            }
        }
        SynKind::ParenthesizedExpression => expr
            .named_children()
            .next()
            .map_or_else(|| "value".to_owned(), hoisted_name),
        _ => "value".to_owned(),
    }
}

/// The word a name, attribute or string-keyed subscript contributes to a local's name.
pub(super) fn expression_word(node: PyNode<'_>) -> Option<String> {
    let raw = match node.kind() {
        SynKind::Identifier => node.text().to_owned(),
        SynKind::Attribute => node.field(SynField::Attribute)?.text().to_owned(),
        SynKind::Subscript => python_string_literal(node.field(SynField::Subscript)?)?,
        SynKind::Call => return expression_word(node.field(SynField::Function)?),
        _ => return None,
    };
    identifier_word(&raw)
}

/// The left operand a mask compares, as in `frame["a"] > 1` -> `a` or `(x > 0) & (y < 1)` -> `x`.
fn compared_word(node: PyNode<'_>) -> Option<String> {
    match node.kind() {
        SynKind::ComparisonOperator
        | SynKind::BooleanOperator
        | SynKind::BinaryOperator
        | SynKind::UnaryOperator
        | SynKind::NotOperator
        | SynKind::ParenthesizedExpression => compared_word(node.named_children().next()?),
        _ => expression_word(node),
    }
}

pub(super) fn is_valid_python_identifier(name: &str) -> bool {
    const KEYWORDS: &[&str] = &[
        "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class",
        "continue", "def", "del", "elif", "else", "except", "finally", "for", "from", "global",
        "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return",
        "try", "while", "with", "yield",
    ];
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first == '_' || first.is_alphabetic()) {
        return false;
    }
    chars.all(|c| c == '_' || c.is_alphanumeric()) && !KEYWORDS.contains(&name)
}

/// Turns arbitrary text into a lowercase identifier word, or `None` if nothing usable remains.
pub(super) fn identifier_word(raw: &str) -> Option<String> {
    let mut word = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if (!ch.is_ascii_alphanumeric() || ch.is_ascii_uppercase())
            && !word.is_empty()
            && !word.ends_with('_')
        {
            word.push('_');
        }
        if ch.is_ascii_alphanumeric() {
            word.push(ch.to_ascii_lowercase());
        }
    }
    let word = word.trim_end_matches('_');
    (!word.is_empty() && !word.starts_with(|c: char| c.is_ascii_digit())).then(|| word.to_owned())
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
    use xpd_python::SyntaxView;

    fn apply_materialized_fix(src: &str) -> Option<String> {
        let view = SyntaxView::parse(src);
        assert_eq!(view.error_count(), 0, "{src}");
        let effects = CallEffects::of(view.root(src));
        let findings = crate::optimize::findings(&effects);
        let finding = findings
            .into_iter()
            .find(|item| item.rule == "materialized-for-one")
            .unwrap_or_else(|| panic!("expected materialized-for-one finding for:\n{src}"));
        let mut used_names = collect_identifiers(effects.root());
        let fix = optimize_fix(
            finding.rule,
            &effects,
            &finding.lines,
            &finding.spans,
            &mut used_names,
        )?;
        let source = xpd_fix::FileSource::python(view.root(src));
        let fix = xpd_fix::FileFix::new(&source, fix, xpd_fix::Consent::None).expect("checked fix");
        Some(fix.apply(src))
    }

    fn direct_sort_values_head(src: &str) -> Option<Edit> {
        let view = SyntaxView::parse(src);
        let outer = view
            .root(src)
            .dfs()
            .find(|node| node.kind() == SynKind::Call)
            .expect("outer call");
        rewrite_sort_values_head(outer)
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
                xpd_python::parses_python(&rewritten),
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

    #[test]
    fn flaky_fix_targets_only_the_reported_line() {
        let source = "import random\r\nfrom random import Random\r\nvalue = Random()\r\n";
        let view = SyntaxView::parse(source);
        let root = view.root(source);
        assert!(harden_python_flaky(root, 2).is_none());
        let fix = harden_python_flaky(root, 3).expect("seed constructor");
        assert_eq!(fix.level, Applicability::Unsafe);
        assert_eq!(
            xpd_fix::edit::splice(source, &fix.edits),
            source.replace("Random()", "Random(0)")
        );
    }
}
