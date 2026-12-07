//! Proactive Python bloat detectors wired into `xpd check`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use crate::settings::{
    FileRatchet, MAX_FUNCTION_STATEMENTS, MAX_MODULE_STATEMENTS, PROJECT_FILE, PROJECT_TABLE,
    RATCHET, SizeRatchet, load_ratchet, normalize_rel_path, parse_ratchet_table,
};
use crate::source::File;
use crate::syntax::Node;
use crate::toml;
use anyhow::{Context as _, Result, ensure};

/// Fewest repeated occurrences of a structurally identical statement group to flag.
const MIN_REPEATED_GROUPS: usize = 3;
/// Fewest statements per repeated group so replacing `k` groups (`k >= 3`) with `derived = {}`
/// plus one `for` loop (`2 + s` statements) is strictly shorter than the `k * s` statements replaced.
const MIN_GROUP_STATEMENTS: usize = 2;
/// Maximum distinct varying parts printed in a `python/repeated-block` message.
const MAX_PARTS_SHOWN: usize = 4;

/// Statement counts computed once per Python file for size-ratchet rules.
#[derive(Debug)]
pub(crate) struct FileSizeSummary {
    pub(crate) module_statements: usize,
    pub(crate) functions: BTreeMap<String, usize>,
}

/// Whether a container's first string statement is a docstring excluded from statement counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LeadingDocstring {
    Skip,
    Count,
}

/// Computes module and per-function executable statement counts for `root`.
pub(crate) fn summarize_file_sizes(root: &Node<'_>) -> FileSizeSummary {
    let module_statements = count_statements_in_container(root, LeadingDocstring::Skip);
    let mut functions: BTreeMap<String, usize> = BTreeMap::new();
    for node in root.dfs() {
        if node.kind() == "function_definition"
            && let Some(key) = function_key(&node)
        {
            let count = count_function_statements(&node);
            functions
                .entry(key)
                .and_modify(|existing| *existing = (*existing).max(count))
                .or_insert(count);
        }
    }
    FileSizeSummary {
        module_statements,
        functions,
    }
}

/// Returns the qualified name of `func` within its module (for example `ClassName.method`).
pub(crate) fn function_key(func: &Node<'_>) -> Option<String> {
    let mut parts = vec![func.field("name")?.text().into_owned()];
    for ancestor in func.ancestors() {
        if matches!(
            &*ancestor.kind(),
            "class_definition" | "function_definition"
        ) && let Some(name) = ancestor.field("name")
        {
            parts.push(name.text().into_owned());
        }
    }
    parts.reverse();
    Some(parts.join("."))
}

/// Counts all executable statements inside `func`'s body, including nested blocks and functions,
/// excluding comments and leading docstrings.
pub(crate) fn count_function_statements(func: &Node<'_>) -> usize {
    func.field("body").map_or(0, |body| {
        count_statements_in_container(&body, LeadingDocstring::Skip)
    })
}

/// Whether `kind` is an executable Python statement node in tree-sitter-python.
fn is_statement_kind(kind: &str) -> bool {
    matches!(
        kind,
        "expression_statement"
            | "return_statement"
            | "delete_statement"
            | "raise_statement"
            | "pass_statement"
            | "break_statement"
            | "continue_statement"
            | "global_statement"
            | "nonlocal_statement"
            | "assert_statement"
            | "import_statement"
            | "import_from_statement"
            | "future_import_statement"
            | "type_alias_statement"
            | "exec_statement"
            | "print_statement"
            | "if_statement"
            | "for_statement"
            | "while_statement"
            | "with_statement"
            | "try_statement"
            | "match_statement"
            | "function_definition"
            | "class_definition"
    )
}

/// Recursively counts executable statements inside a `module` or `block` container.
fn count_statements_in_container(container: &Node<'_>, docstring: LeadingDocstring) -> usize {
    let mut total = 0;
    let mut seen_code = false;
    for child in container.named_children() {
        let kind = child.kind();
        if kind.contains("comment") {
            continue;
        }
        if !seen_code && docstring == LeadingDocstring::Skip && is_docstring_statement(&child) {
            seen_code = true;
            continue;
        }
        seen_code = true;
        total += count_statement_node(&child);
    }
    total
}

/// Counts one statement node and any nested statements inside its clauses or bodies.
fn count_statement_node(node: &Node<'_>) -> usize {
    let kind = node.kind();
    if kind == "decorated_definition" {
        return node
            .named_children()
            .filter(|child| matches!(&*child.kind(), "function_definition" | "class_definition"))
            .map(|child| count_statement_node(&child))
            .sum();
    }
    if !is_statement_kind(&kind) {
        return 0;
    }
    let mut total = 1;
    let body_docstring = if matches!(&*kind, "function_definition" | "class_definition") {
        LeadingDocstring::Skip
    } else {
        LeadingDocstring::Count
    };
    for child in node.named_children() {
        let child_kind = child.kind();
        if child_kind == "block" {
            total += count_statements_in_container(&child, body_docstring);
        } else if matches!(
            &*child_kind,
            "elif_clause"
                | "else_clause"
                | "except_clause"
                | "except_group_clause"
                | "finally_clause"
                | "case_clause"
                | "case_block"
        ) {
            for grand in child.named_children() {
                if grand.kind() == "block" {
                    total += count_statements_in_container(&grand, LeadingDocstring::Count);
                } else if grand.kind() == "case_clause" {
                    for part in grand.named_children() {
                        if part.kind() == "block" {
                            total += count_statements_in_container(&part, LeadingDocstring::Count);
                        }
                    }
                }
            }
        }
    }
    total
}

/// Returns the diagnostic message for `python/module-too-large` under fixed limits and `ratchet`.
pub(crate) fn module_size_message(
    summary: &FileSizeSummary,
    file: File<'_>,
    ratchet: &SizeRatchet,
) -> Option<String> {
    let cur_mod = summary.module_statements;
    let Some(rec) = ratchet.entry_for(file.path, file.disk) else {
        return (cur_mod > MAX_MODULE_STATEMENTS).then(|| {
            format!(
                "This module has {cur_mod} statements (limit {MAX_MODULE_STATEMENTS}). Delete repeated or dead code until the module fits within the limit."
            )
        });
    };
    if let Some(violation) = ratchet.head_violation_for(file.path, file.disk) {
        if violation.added_entry {
            return Some(format!(
                "This module was added to [tool.xpd.ratchet] after the ratchet was established ({cur_mod} statements, limit {MAX_MODULE_STATEMENTS}). Remove its ratchet entry and delete statements until the module fits within the limit."
            ));
        }
        if let Some((was, now)) = violation.raised_module {
            return Some(format!(
                "This module's [tool.xpd.ratchet] statements ceiling was raised from {was} to {now}. Restore the ceiling to at most {was} and delete statements until it fits."
            ));
        }
    }
    if cur_mod > rec.statements {
        return Some(format!(
            "This module has {cur_mod} statements, above its recorded ratchet ceiling of {} (limit {MAX_MODULE_STATEMENTS}). Delete statements until it is at or below {}.",
            rec.statements, rec.statements
        ));
    }
    if cur_mod >= rec.statements
        && let Some((fn_name, &cap_fn)) = rec
            .functions
            .iter()
            .find(|(name, _)| !summary.functions.contains_key(*name))
    {
        return Some(format!(
            "Recorded oversized function `{fn_name}` ({cap_fn} statements) was removed or split without shrinking the module ({cur_mod} statements vs {} recorded). Delete statements instead of moving them into helpers.",
            rec.statements
        ));
    }
    if cur_mod < rec.statements {
        return Some(match module_ratchet_edit(summary, rec) {
            Some(ModuleRatchetEdit::Remove) => format!(
                "This module shrank to {cur_mod} statements and now fits within all size limits. Run xpd check --fix to remove its ratchet entry."
            ),
            Some(ModuleRatchetEdit::Lower(_)) => format!(
                "This module shrank to {cur_mod} statements below its recorded ratchet ceiling of {}. Run xpd check --fix to lower the ceiling and update its recorded functions.",
                rec.statements
            ),
            None => format!(
                "This module shrank to {cur_mod} statements. Reduce its unrecorded oversized functions to at most {MAX_FUNCTION_STATEMENTS} statements each, then run xpd check --fix to update its ratchet entry."
            ),
        });
    }
    None
}

pub(crate) enum ModuleRatchetEdit {
    Remove,
    Lower(FileRatchet),
}

pub(crate) fn module_ratchet_edit(
    summary: &FileSizeSummary,
    recorded: &FileRatchet,
) -> Option<ModuleRatchetEdit> {
    if summary.module_statements >= recorded.statements {
        return None;
    }
    let fits = summary.module_statements <= MAX_MODULE_STATEMENTS;
    if fits
        && summary
            .functions
            .values()
            .all(|count| *count <= MAX_FUNCTION_STATEMENTS)
    {
        return Some(ModuleRatchetEdit::Remove);
    }
    let functions: BTreeMap<_, _> = recorded
        .functions
        .iter()
        .filter_map(|(name, cap)| {
            let count = summary.functions.get(name)?;
            (*count > MAX_FUNCTION_STATEMENTS).then(|| (name.clone(), *cap.min(count)))
        })
        .collect();
    if fits && functions.is_empty() {
        return None;
    }
    Some(ModuleRatchetEdit::Lower(FileRatchet {
        statements: summary.module_statements,
        functions,
    }))
}

/// Returns the diagnostic message for `python/function-too-large` under fixed limits and `ratchet`.
pub(crate) fn function_size_message(
    func: &Node<'_>,
    summary: &FileSizeSummary,
    file: File<'_>,
    ratchet: &SizeRatchet,
) -> Option<String> {
    let fn_name = function_key(func)?;
    let cur_fn = count_function_statements(func);
    let Some(rec) = ratchet.entry_for(file.path, file.disk) else {
        return (cur_fn > MAX_FUNCTION_STATEMENTS).then(|| {
            format!(
                "Function `{fn_name}` has {cur_fn} statements (limit {MAX_FUNCTION_STATEMENTS}). Collapse repeated work into loops or data-driven mappings instead of moving statements into helpers."
            )
        });
    };
    if let Some(violation) = ratchet.head_violation_for(file.path, file.disk)
        && let Some((was, now)) = violation.raised_functions.get(&fn_name)
    {
        return Some(match was {
            Some(was) => format!(
                "Function `{fn_name}` had its [tool.xpd.ratchet] ceiling raised from {was} to {now}. Restore the ceiling to at most {was} and delete statements until it fits."
            ),
            None => format!(
                "Function `{fn_name}` was added to [tool.xpd.ratchet] at {now} statements after the ratchet was established. Remove its ratchet entry and collapse repeated work into loops or data-driven mappings."
            ),
        });
    }
    let cur_mod = summary.module_statements;
    let Some(&cap_fn) = rec.functions.get(&fn_name) else {
        return (cur_fn > MAX_FUNCTION_STATEMENTS).then(|| {
            format!(
                "Function `{fn_name}` has {cur_fn} statements (limit {MAX_FUNCTION_STATEMENTS}). Collapse repeated work into loops or data-driven mappings instead of moving statements into helpers."
            )
        });
    };
    if cur_fn > cap_fn {
        return Some(format!(
            "Function `{fn_name}` has {cur_fn} statements, above its recorded ratchet ceiling of {cap_fn} (limit {MAX_FUNCTION_STATEMENTS}). Delete statements until it is at or below {cap_fn}."
        ));
    }
    if cur_fn < cap_fn {
        if cur_mod >= rec.statements {
            return Some(format!(
                "Function `{fn_name}` shrank from {cap_fn} to {cur_fn} statements without shrinking the module ({cur_mod} statements vs {} recorded). Delete statements instead of moving them into helpers.",
                rec.statements
            ));
        }
        if cur_fn <= MAX_FUNCTION_STATEMENTS {
            let any_fn_over = summary
                .functions
                .values()
                .any(|&count| count > MAX_FUNCTION_STATEMENTS);
            if cur_mod <= MAX_MODULE_STATEMENTS && !any_fn_over {
                return None;
            }
            return Some(format!(
                "Function `{fn_name}` shrank to {cur_fn} statements and now fits within the limit ({MAX_FUNCTION_STATEMENTS}). Remove `{fn_name}` from its [tool.xpd.ratchet] functions table."
            ));
        }
        return Some(format!(
            "Function `{fn_name}` shrank to {cur_fn} statements below its recorded ratchet ceiling of {cap_fn}. Lower its [tool.xpd.ratchet] ceiling to {cur_fn}."
        ));
    }
    None
}

/// A leaf token captured from a statement for structural comparison.
#[derive(Debug)]
struct LeafToken {
    kind_id: u16,
    text: String,
    may_vary: bool,
}

/// Canonical tree skeleton and tokens for one executable statement.
#[derive(Debug)]
struct StmtTokens {
    skeleton: Vec<(u16, usize)>,
    leaves: Vec<LeafToken>,
    fingerprint: u64,
}

/// Best repeated-block match found inside one function.
#[derive(Debug)]
struct RepeatedGroup {
    occurrences: usize,
    group_size: usize,
    parts: Vec<String>,
    used_starts: Vec<usize>,
}

/// Builds an unsafe loop-collapse fix for repeated string-only varying statement blocks.
pub(crate) fn repeated_block_fix(
    func: &Node<'_>,
    source: &str,
) -> Option<Vec<crate::text_edit::Replacement>> {
    let body = func.field("body")?;
    let mut blocks = Vec::new();
    collect_owned_blocks(&body, &mut blocks);
    for block in blocks {
        let Some(group) = find_repeated_group_in_block(&block) else {
            continue;
        };
        if let Some(rep) = collapse_repeated_group(&block, &group, source) {
            return Some(vec![rep]);
        }
    }
    None
}

fn collapse_repeated_group(
    block: &Node<'_>,
    group: &RepeatedGroup,
    source: &str,
) -> Option<crate::text_edit::Replacement> {
    let stmts: Vec<Node<'_>> = block
        .named_children()
        .enumerate()
        .filter(|(idx, child)| {
            !(child.kind().contains("comment") || *idx == 0 && is_docstring_statement(child))
        })
        .map(|(_, child)| child)
        .collect();
    if group.used_starts.len() < MIN_REPEATED_GROUPS {
        return None;
    }
    for pair in group.used_starts.windows(2) {
        if pair[0] + group.group_size != pair[1] {
            return None;
        }
    }
    let first_start = *group.used_starts.first()?;
    let last_end_idx = group.used_starts.last()? + group.group_size;
    let first_stmt = stmts.get(first_start)?;
    let last_stmt = stmts.get(last_end_idx.checked_sub(1)?)?;
    let first_part = group.parts.first()?;
    let template_start = first_stmt.range().start;
    let template_end = stmts.get(first_start + group.group_size - 1)?.range().end;
    let template_raw = &source[template_start..template_end];
    let line_start = source[..template_start].rfind('\n').map_or(0, |p| p + 1);
    let indent = &source[line_start..template_start];
    if indent.bytes().any(|b| b != b' ' && b != b'\t') {
        return None;
    }
    let parts_tuple = group
        .parts
        .iter()
        .map(|p| format!("{p:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    let quoted_double = format!("\"{first_part}\"");
    let quoted_single = format!("'{first_part}'");
    if template_raw.contains(&quoted_double) || template_raw.contains(&quoted_single) {
        let body_replaced = template_raw
            .replace(&quoted_double, "part")
            .replace(&quoted_single, "part");
        if !body_replaced.contains(first_part) {
            return Some(format_loop_replacement(
                template_start,
                last_stmt.range().end,
                &body_replaced,
                indent,
                &parts_tuple,
            ));
        }
    }
    if let Some(body_replaced) = rewrite_string_affix_block(
        &stmts[first_start..first_start + group.group_size],
        template_start,
        template_end,
        first_part,
        source,
    ) {
        return Some(format_loop_replacement(
            template_start,
            last_stmt.range().end,
            &body_replaced,
            indent,
            &parts_tuple,
        ));
    }
    collapse_assign_echo_group(
        &stmts,
        first_start,
        last_end_idx,
        group,
        indent,
        &parts_tuple,
        source,
    )
}

fn format_loop_replacement(
    start: usize,
    end: usize,
    body_replaced: &str,
    indent: &str,
    parts_tuple: &str,
) -> crate::text_edit::Replacement {
    let mut loop_body = String::new();
    for (idx, line) in body_replaced.lines().enumerate() {
        let trimmed = if idx == 0 {
            line
        } else {
            line.strip_prefix(indent).unwrap_or(line)
        };
        if !trimmed.is_empty() {
            loop_body.push_str(indent);
            loop_body.push_str("    ");
            loop_body.push_str(trimmed);
        }
        loop_body.push('\n');
    }
    let loop_code = format!(
        "for part in ({parts_tuple}):\n{}",
        loop_body.trim_end_matches('\n')
    );
    crate::text_edit::Replacement {
        range: start..end,
        text: loop_code,
    }
}

fn rewrite_string_affix_block(
    group_stmts: &[Node<'_>],
    template_start: usize,
    template_end: usize,
    first_part: &str,
    source: &str,
) -> Option<String> {
    let raw = &source[template_start..template_end];
    let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    for stmt in group_stmts {
        for child in stmt.dfs() {
            if child.kind() != "string" {
                continue;
            }
            let txt = child.text();
            if !txt.contains(first_part) || txt.contains(['{', '}']) {
                continue;
            }
            let quote = if txt.starts_with('"') {
                "\""
            } else if txt.starts_with('\'') {
                "'"
            } else {
                return None;
            };
            let inner = txt.strip_prefix(quote)?.strip_suffix(quote)?;
            let repl = if inner == first_part {
                "part".to_owned()
            } else {
                format!("f{quote}{}{quote}", inner.replace(first_part, "{part}"))
            };
            let r = child.range();
            edits.push((r.start - template_start..r.end - template_start, repl));
        }
    }
    if edits.is_empty() {
        return None;
    }
    edits.sort_by_key(|(r, _)| r.start);
    if edits.windows(2).any(|w| w[0].0.end > w[1].0.start) {
        return None;
    }
    let mut out = String::with_capacity(raw.len() + 32);
    let mut pos = 0;
    for (r, repl) in edits {
        out.push_str(&raw[pos..r.start]);
        out.push_str(&repl);
        pos = r.end;
    }
    out.push_str(&raw[pos..]);
    if out.contains(first_part) {
        return None;
    }
    Some(out)
}

fn collapse_assign_echo_group(
    stmts: &[Node<'_>],
    first_start: usize,
    last_end_idx: usize,
    group: &RepeatedGroup,
    indent: &str,
    parts_tuple: &str,
    source: &str,
) -> Option<crate::text_edit::Replacement> {
    let first_part = group.parts.first()?;
    let prefix = format!("{first_part}_");
    let mut suffixes = Vec::with_capacity(group.group_size);
    let mut rhs_nodes = Vec::with_capacity(group.group_size);
    for stmt in &stmts[first_start..first_start + group.group_size] {
        if stmt.kind() != "expression_statement" {
            return None;
        }
        let assign = stmt
            .named_children()
            .next()
            .filter(|n| n.kind() == "assignment")?;
        let lhs = assign.field("left").filter(|l| l.kind() == "identifier")?;
        let lhs_name = lhs.text();
        let suffix = lhs_name.strip_prefix(&prefix)?;
        if suffix.is_empty() {
            return None;
        }
        suffixes.push(suffix.to_owned());
        rhs_nodes.push(assign.field("right")?);
    }
    let ret_stmt = stmts.get(last_end_idx)?;
    if ret_stmt.kind() != "return_statement" {
        return None;
    }
    let call = ret_stmt
        .named_children()
        .next()
        .filter(|n| n.kind() == "call")?;
    let func = call.field("function").filter(|f| f.kind() == "attribute")?;
    if func.field("attribute")?.text() != "assign" {
        return None;
    }
    let base_expr = func.field("object")?.text().into_owned();
    let args = call.field("arguments")?;
    let mut expected_vars: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for part in &group.parts {
        for suffix in &suffixes {
            expected_vars.insert(format!("{part}_{suffix}"));
        }
    }
    let mut seen_vars: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for arg in args.named_children() {
        if arg.kind() == "comment" {
            continue;
        }
        if arg.kind() != "keyword_argument" {
            return None;
        }
        let k = arg.field("name")?.text();
        let v = arg.field("value")?;
        if v.kind() != "identifier" || v.text() != k {
            return None;
        }
        seen_vars.insert(k.into_owned());
    }
    if seen_vars != expected_vars {
        return None;
    }
    let local_names: std::collections::BTreeSet<String> = suffixes
        .iter()
        .map(|s| format!("{first_part}_{s}"))
        .collect();
    let mut lines = vec![
        "derived = {}".to_owned(),
        format!("{indent}for part in ({parts_tuple}):"),
    ];
    for (suffix, rhs) in suffixes.iter().zip(&rhs_nodes) {
        let rewritten = rewrite_prefix_expr(rhs, source, &prefix, &local_names)?;
        lines.push(format!(
            "{indent}    derived[f\"{{part}}_{suffix}\"] = {rewritten}"
        ));
    }
    lines.push(format!("{indent}return {base_expr}.assign(**derived)"));
    let template_start = stmts.get(first_start)?.range().start;
    Some(crate::text_edit::Replacement {
        range: template_start..ret_stmt.range().end,
        text: lines.join("\n"),
    })
}

fn rewrite_prefix_expr(
    node: &Node<'_>,
    source: &str,
    prefix: &str,
    local_names: &std::collections::BTreeSet<String>,
) -> Option<String> {
    let base = node.range().start;
    let raw = &source[node.range()];
    let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    for child in node.dfs() {
        if child.kind() == "string" {
            let txt = child.text();
            if txt.contains(prefix) {
                if txt.contains(['{', '}']) {
                    return None;
                }
                let quote = if txt.starts_with('"') {
                    "\""
                } else if txt.starts_with('\'') {
                    "'"
                } else {
                    return None;
                };
                let inner = txt.strip_prefix(quote)?.strip_suffix(quote)?;
                let replaced = inner.replace(prefix, "{part}_");
                let r = child.range();
                edits.push((
                    r.start - base..r.end - base,
                    format!("f{quote}{replaced}{quote}"),
                ));
            }
        } else if child.kind() == "identifier" && local_names.contains(child.text().as_ref()) {
            let suffix = child.text().strip_prefix(prefix)?.to_owned();
            let r = child.range();
            edits.push((
                r.start - base..r.end - base,
                format!("derived[f\"{{part}}_{suffix}\"]"),
            ));
        }
    }
    edits.sort_by_key(|(r, _)| r.start);
    if edits.windows(2).any(|w| w[0].0.end > w[1].0.start) {
        return None;
    }
    let mut out = String::with_capacity(raw.len() + 32);
    let mut pos = 0;
    for (r, repl) in edits {
        out.push_str(&raw[pos..r.start]);
        out.push_str(&repl);
        pos = r.end;
    }
    out.push_str(&raw[pos..]);
    if out.contains(prefix) {
        return None;
    }
    Some(out)
}

/// Returns the diagnostic message if `func` repeats three or more structurally identical
/// statement groups that differ in one name part.
pub(crate) fn repeated_block_message(func: &Node<'_>) -> Option<String> {
    let body = func.field("body")?;
    let mut blocks = Vec::new();
    collect_owned_blocks(&body, &mut blocks);
    let mut best: Option<RepeatedGroup> = None;
    for block in blocks {
        if let Some(group) = find_repeated_group_in_block(&block) {
            let score = group.occurrences * group.group_size;
            let better = best
                .as_ref()
                .is_none_or(|prev| score > prev.occurrences * prev.group_size);
            if better {
                best = Some(group);
            }
        }
    }
    let group = best?;
    let shown = group
        .parts
        .iter()
        .take(MAX_PARTS_SHOWN)
        .map(|part| format!("`{part}`"))
        .collect::<Vec<_>>()
        .join(", ");
    let extra = if group.parts.len() > MAX_PARTS_SHOWN {
        format!(", and {} more", group.parts.len() - MAX_PARTS_SHOWN)
    } else {
        String::new()
    };
    let label = format!("{}-statement", group.group_size);
    Some(format!(
        "This function repeats {} structurally identical {label} blocks that differ only in {shown}{extra}. Replace them with one for loop over the varying part that builds each name from it and updates one dict with derived |= ....",
        group.occurrences
    ))
}

/// Collects every statement `block` owned by a function body, excluding nested definitions.
fn collect_owned_blocks<'r>(node: &Node<'r>, blocks: &mut Vec<Node<'r>>) {
    if node.kind() == "block" {
        blocks.push(node.clone());
    }
    for child in node.children() {
        if matches!(&*child.kind(), "function_definition" | "class_definition") {
            continue;
        }
        collect_owned_blocks(&child, blocks);
    }
}

/// Whether `statement` is a standalone string expression used as a docstring.
fn is_docstring_statement(statement: &Node<'_>) -> bool {
    if statement.kind() != "expression_statement" {
        return false;
    }
    let Some(value) = statement.named_children().next() else {
        return false;
    };
    matches!(&*value.kind(), "string" | "concatenated_string") && !has_interpolation(&value)
}

/// Whether `node` contains an f-string `interpolation` descendant.
fn has_interpolation(node: &Node<'_>) -> bool {
    node.dfs().any(|part| part.kind() == "interpolation")
}

/// Extracts the inner content of a plain string literal without quotes.
fn unquote_string(raw: &str) -> String {
    let body = raw
        .trim_start_matches(['r', 'R', 'u', 'U', 'b', 'B', 'f', 'F'])
        .trim();
    for quote in ["\"\"\"", "'''", "\"", "'"] {
        if let Some(inner) = body
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
        {
            return inner.to_owned();
        }
    }
    body.to_owned()
}

/// Whether an identifier node may vary across structurally identical blocks.
fn identifier_may_vary(node: &Node<'_>) -> bool {
    let Some(parent) = node.parent() else {
        return true;
    };
    match &*parent.kind() {
        "call" => parent
            .field("function")
            .is_none_or(|callee| callee.node_id() != node.node_id()),
        "attribute" => parent
            .field("attribute")
            .is_none_or(|attr| attr.node_id() != node.node_id()),
        "keyword_argument" => parent
            .field("name")
            .is_none_or(|name| name.node_id() != node.node_id()),
        _ => true,
    }
}

/// Walks `node` to populate `skeleton` and `leaves`.
fn visit_statement(node: &Node<'_>, skeleton: &mut Vec<(u16, usize)>, leaves: &mut Vec<LeafToken>) {
    let kind = node.kind();
    if kind.contains("comment") {
        return;
    }
    if kind == "string" && !has_interpolation(node) {
        skeleton.push((node.kind_id(), 0));
        leaves.push(LeafToken {
            kind_id: node.kind_id(),
            text: unquote_string(&node.text()),
            may_vary: true,
        });
        return;
    }
    let children: Vec<_> = node
        .children()
        .filter(|child| !child.kind().contains("comment"))
        .collect();
    skeleton.push((node.kind_id(), children.len()));
    if children.is_empty() {
        let may_vary = match &*kind {
            "identifier" => identifier_may_vary(node),
            "string_content" => true,
            _ => false,
        };
        leaves.push(LeafToken {
            kind_id: node.kind_id(),
            text: node.text().into_owned(),
            may_vary,
        });
        return;
    }
    for child in &children {
        visit_statement(child, skeleton, leaves);
    }
}

/// Builds the structural representation and fingerprint of one statement.
fn tokenize_statement(statement: &Node<'_>) -> StmtTokens {
    let mut skeleton = Vec::new();
    let mut leaves = Vec::new();
    visit_statement(statement, &mut skeleton, &mut leaves);
    let mut hasher = DefaultHasher::new();
    skeleton.hash(&mut hasher);
    for leaf in &leaves {
        leaf.kind_id.hash(&mut hasher);
        leaf.may_vary.hash(&mut hasher);
        if !leaf.may_vary {
            leaf.text.hash(&mut hasher);
        }
    }
    StmtTokens {
        skeleton,
        leaves,
        fingerprint: hasher.finish(),
    }
}

/// Whether two statements have the exact same tree skeleton and identical fixed tokens.
fn same_structure(a: &StmtTokens, b: &StmtTokens) -> bool {
    a.fingerprint == b.fingerprint
        && a.skeleton == b.skeleton
        && a.leaves.len() == b.leaves.len()
        && a.leaves.iter().zip(&b.leaves).all(|(left, right)| {
            left.kind_id == right.kind_id
                && left.may_vary == right.may_vary
                && (left.may_vary || left.text == right.text)
        })
}

/// Scans one `block` for the strongest repeated statement group differing in one name part.
fn find_repeated_group_in_block(block: &Node<'_>) -> Option<RepeatedGroup> {
    let mut stmts = Vec::new();
    for (index, child) in block.named_children().enumerate() {
        if child.kind().contains("comment") {
            continue;
        }
        if index == 0 && is_docstring_statement(&child) {
            continue;
        }
        stmts.push(tokenize_statement(&child));
    }
    let total = stmts.len();
    if total < MIN_REPEATED_GROUPS * MIN_GROUP_STATEMENTS {
        return None;
    }
    let mut by_fp: HashMap<u64, Vec<usize>> = HashMap::new();
    for (index, stmt) in stmts.iter().enumerate() {
        by_fp.entry(stmt.fingerprint).or_default().push(index);
    }
    let mut covered = vec![false; total];
    let mut best: Option<RepeatedGroup> = None;
    for group_size in (MIN_GROUP_STATEMENTS..=total / MIN_REPEATED_GROUPS).rev() {
        for start in 0..=total - MIN_REPEATED_GROUPS * group_size {
            if covered[start..start + group_size].iter().any(|&used| used) {
                continue;
            }
            let Some(candidates) = by_fp.get(&stmts[start].fingerprint) else {
                continue;
            };
            if candidates.len() < MIN_REPEATED_GROUPS {
                continue;
            }
            let mut starts = vec![start];
            let mut min_next = start + group_size;
            for &pos in candidates {
                if pos < min_next || pos + group_size > total {
                    continue;
                }
                if covered[pos..pos + group_size].iter().any(|&used| used) {
                    continue;
                }
                let matches = (0..group_size)
                    .all(|offset| same_structure(&stmts[start + offset], &stmts[pos + offset]));
                if matches {
                    starts.push(pos);
                    min_next = pos + group_size;
                }
            }
            if starts.len() < MIN_REPEATED_GROUPS {
                continue;
            }
            let matched = match_starts(&stmts, &starts, group_size);
            if let Some((used_starts, parts)) = matched {
                for &pos in &used_starts {
                    covered[pos..pos + group_size].fill(true);
                }
                let group = RepeatedGroup {
                    occurrences: used_starts.len(),
                    group_size,
                    parts,
                    used_starts,
                };
                let score = group.occurrences * group.group_size;
                let better = best
                    .as_ref()
                    .is_none_or(|prev| score > prev.occurrences * prev.group_size);
                if better {
                    best = Some(group);
                }
            }
        }
    }
    best
}

/// Checks `starts` as a whole, then falls back to contiguous runs of `starts` spaced by
/// `group_size` so an unrelated same-shape statement elsewhere does not hide a repeated run.
fn match_starts(
    stmts: &[StmtTokens],
    starts: &[usize],
    group_size: usize,
) -> Option<(Vec<usize>, Vec<String>)> {
    if let Some(parts) = single_varying_part(stmts, starts, group_size) {
        return Some((starts.to_vec(), parts));
    }
    if starts.len() <= MIN_REPEATED_GROUPS {
        return None;
    }
    let mut run_start = 0;
    while run_start < starts.len() {
        let mut run_end = run_start + 1;
        while run_end < starts.len() && starts[run_end] == starts[run_end - 1] + group_size {
            run_end += 1;
        }
        let run = &starts[run_start..run_end];
        if run.len() >= MIN_REPEATED_GROUPS
            && let Some(parts) = single_varying_part(stmts, run, group_size)
        {
            return Some((run.to_vec(), parts));
        }
        run_start = run_end;
    }
    None
}

/// Verifies that every differing leaf across `starts` yields the exact same sequence of
/// distinct non-empty varying parts.
fn single_varying_part(
    stmts: &[StmtTokens],
    starts: &[usize],
    group_size: usize,
) -> Option<Vec<String>> {
    let mut expected_parts: Option<Vec<String>> = None;
    let mut has_affix = false;
    for offset in 0..group_size {
        let leaf_count = stmts[starts[0] + offset].leaves.len();
        for leaf_idx in 0..leaf_count {
            let texts: Vec<&str> = starts
                .iter()
                .map(|&pos| stmts[pos + offset].leaves[leaf_idx].text.as_str())
                .collect();
            if texts.iter().all(|&text| text == texts[0]) {
                continue;
            }
            if !stmts[starts[0] + offset].leaves[leaf_idx].may_vary {
                return None;
            }
            let (parts, affix) = extract_varying_parts(&texts)?;
            has_affix |= affix;
            match &expected_parts {
                Some(expected) if *expected != parts => return None,
                Some(_) => {}
                None => expected_parts = Some(parts),
            }
        }
    }
    let parts = expected_parts?;
    if !has_affix {
        return None;
    }
    Some(parts)
}

/// Strips the longest common separator-bounded prefix and suffix of `texts`, returning the
/// distinct non-empty whole middle parts (or whole identifiers when no separator-bounded affix is
/// shared) and whether a non-empty affix was shared.
fn extract_varying_parts(texts: &[&str]) -> Option<(Vec<String>, bool)> {
    let first = texts.first()?;
    let min_bytes = texts.iter().map(|text| text.len()).min()?;
    let raw_prefix = longest_common_prefix(texts, min_bytes);
    let mut prefix = back_off_to_separator(&first[..raw_prefix]);
    if prefix >= min_bytes && prefix > 0 {
        prefix = back_off_to_separator(&first[..prefix - 1]);
    }
    let raw_suffix = longest_common_suffix(texts, min_bytes.saturating_sub(prefix));
    let mut suffix = back_off_suffix_to_separator(&first[first.len() - raw_suffix..]);
    if prefix + suffix >= min_bytes && suffix > 0 {
        suffix = back_off_suffix_to_separator(&first[first.len() - suffix + 1..]);
    }
    let mut parts = Vec::with_capacity(texts.len());
    let mut unique = HashSet::with_capacity(texts.len());
    for &text in texts {
        let end = text.len().checked_sub(suffix)?;
        if prefix >= end || !text.is_char_boundary(prefix) || !text.is_char_boundary(end) {
            return None;
        }
        let part = &text[prefix..end];
        if part.is_empty() || !unique.insert(part) {
            return None;
        }
        parts.push(part.to_owned());
    }
    Some((parts, prefix > 0 || suffix > 0))
}

/// Byte length of the longest common UTF-8 prefix across `texts`, capped at `max_bytes`.
fn longest_common_prefix(texts: &[&str], max_bytes: usize) -> usize {
    let Some((first, rest)) = texts.split_first() else {
        return 0;
    };
    let mut len = 0;
    for (byte_idx, ch) in first.char_indices() {
        let next = byte_idx + ch.len_utf8();
        if next > max_bytes {
            break;
        }
        let slice = &first[..next];
        if rest.iter().all(|text| text.starts_with(slice)) {
            len = next;
        } else {
            break;
        }
    }
    len
}

/// Byte length of the longest common UTF-8 suffix across `texts`, capped at `max_bytes`.
fn longest_common_suffix(texts: &[&str], max_bytes: usize) -> usize {
    let Some((first, rest)) = texts.split_first() else {
        return 0;
    };
    let mut len = 0;
    for (byte_idx, _) in first.char_indices().rev() {
        let candidate = first.len() - byte_idx;
        if candidate > max_bytes {
            break;
        }
        let slice = &first[byte_idx..];
        if rest.iter().all(|text| text.ends_with(slice)) {
            len = candidate;
        } else {
            break;
        }
    }
    len
}

/// Trims a prefix back to the end of its last separator character, if any.
fn back_off_to_separator(prefix: &str) -> usize {
    prefix
        .char_indices()
        .rev()
        .find(|(_, ch)| matches!(ch, '_' | '-' | '.' | '/'))
        .map_or(0, |(idx, ch)| idx + ch.len_utf8())
}

/// Trims a suffix back to the start of its first separator character, if any.
fn back_off_suffix_to_separator(suffix: &str) -> usize {
    suffix
        .char_indices()
        .find(|(_, ch)| matches!(ch, '_' | '-' | '.' | '/'))
        .map_or(0, |(idx, _)| suffix.len() - idx)
}

impl SizeRatchet {
    pub(crate) fn module_edit(
        &self,
        file: File<'_>,
        summary: &FileSizeSummary,
    ) -> Option<ModuleRatchetEdit> {
        if self
            .head_violation_for(file.path, file.disk)
            .is_some_and(|v| v.added_entry || v.raised_module.is_some())
        {
            return None;
        }
        module_ratchet_edit(summary, self.entry_for(file.path, file.disk)?)
    }

    pub(crate) fn fix_module(&mut self, file: File<'_>, summary: &FileSizeSummary) -> Result<bool> {
        use std::io::Read;
        let Some(key) = self.key_for(file.path, file.disk) else {
            return Ok(false);
        };
        let Some(recorded) = self.files.get(&key) else {
            return Ok(false);
        };
        let Some(edit) = self.module_edit(file, summary) else {
            return Ok(false);
        };
        let path = self
            .root
            .as_ref()
            .context("ratchet file has a project root")?
            .join(PROJECT_FILE);
        let mut handle = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)?;
        handle.lock()?;
        let mut before = String::new();
        handle.read_to_string(&mut before)?;
        let parsed = toml_edit::Document::parse(before.as_str())?;
        let ratchet = parsed
            .get("tool")
            .and_then(|item| item.get("xpd"))
            .and_then(|item| item.get(RATCHET))
            .context("ratchet table disappeared")?;
        ensure!(
            parse_ratchet_table(ratchet, &path)? == self.files,
            "ratchet changed during check"
        );
        let entry = ratchet
            .as_table_like()
            .and_then(|table| table.iter().find(|(raw, _)| normalize_rel_path(raw) == key))
            .context("ratchet entry disappeared")?
            .1;
        let mut changes = RatchetTomlEdits::new(&before);
        if let ModuleRatchetEdit::Lower(new) = &edit {
            changes.lower(&entry["statements"], new.statements)?;
            for (name, cap) in &recorded.functions {
                let item = &entry["functions"][name];
                match new.functions.get(name) {
                    None => changes.remove(item)?,
                    Some(count) if count < cap => changes.lower(item, *count)?,
                    _ => {}
                }
            }
        } else {
            changes.remove(entry)?;
        }
        let after = changes.apply()?;
        let parsed: toml::Toml = after.parse()?;
        let candidate =
            match toml::get(&parsed, &PROJECT_TABLE).and_then(toml_edit::Item::as_table_like) {
                Some(table) => load_ratchet(table, &path)?,
                None => Self::default(),
            };
        let mut expected = self.files.clone();
        match edit {
            ModuleRatchetEdit::Remove => {
                expected.remove(&key);
            }
            ModuleRatchetEdit::Lower(new) => {
                expected.insert(key, new);
            }
        }
        ensure!(
            candidate.files == expected,
            "ratchet edit changed an unexpected ceiling"
        );
        if module_size_message(summary, file, &candidate).is_some() {
            return Ok(false);
        }
        ensure!(
            std::fs::read_to_string(&path)? == before,
            "project file changed during check"
        );
        crate::journal::replace(&path, &after)?;
        *self = candidate;
        Ok(true)
    }
}

struct RatchetTomlEdits<'a> {
    source: &'a str,
    tokens: Vec<toml_parser::lexer::Token>,
    changes: Vec<(std::ops::Range<usize>, String)>,
}

impl<'a> RatchetTomlEdits<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            source,
            tokens: toml_parser::Source::new(source).lex().collect(),
            changes: Vec::new(),
        }
    }

    fn lower(&mut self, item: &toml_edit::Item, count: usize) -> Result<()> {
        self.changes.push((
            item.span().context("missing ceiling position")?,
            count.to_string(),
        ));
        Ok(())
    }

    fn remove(&mut self, item: &toml_edit::Item) -> Result<()> {
        if let Some(table) = item.as_table() {
            if !table.is_implicit() {
                self.erase(table.span().context("missing ratchet header position")?);
            }
            for (_, child) in table {
                self.remove(child)?;
            }
            return Ok(());
        }
        if let Some(inline) = item.as_inline_table().filter(|table| table.is_dotted()) {
            for (_, child) in inline.get_values() {
                self.erase_assignment(
                    child
                        .span()
                        .context("missing dotted ratchet value position")?,
                )?;
            }
            return Ok(());
        }
        self.erase_assignment(item.span().context("missing ratchet value position")?)
    }

    fn erase_assignment(&mut self, span: std::ops::Range<usize>) -> Result<()> {
        use toml_parser::lexer::TokenKind as K;
        let start = self
            .tokens
            .partition_point(|token| token.span().end() <= span.start);
        let prior: Vec<_> = self.tokens[..start]
            .iter()
            .rev()
            .filter(|t| t.kind() != K::Whitespace)
            .collect();
        ensure!(
            prior.first().is_some_and(|t| t.kind() == K::Equals),
            "missing ratchet assignment"
        );
        let mut key = 1;
        while prior.get(key + 1).is_some_and(|t| t.kind() == K::Dot) {
            key += 2;
        }
        let mut range = prior
            .get(key)
            .context("missing ratchet key position")?
            .span()
            .start()..span.end;
        let following = self.tokens.partition_point(|t| t.span().start() < span.end);
        let next = self.tokens[following..]
            .iter()
            .find(|t| !matches!(t.kind(), K::Whitespace | K::Newline | K::Comment));
        if let Some(comma) = next.filter(|t| t.kind() == K::Comma) {
            range.end = comma.span().end();
        } else if let Some(comma) = prior.get(key + 1).filter(|t| t.kind() == K::Comma) {
            range.start = comma.span().start();
        }
        self.erase(range);
        Ok(())
    }

    fn erase(&mut self, range: std::ops::Range<usize>) {
        let start = self.source[..range.start].rfind('\n').map_or(0, |i| i + 1);
        let end = self.source[range.end..]
            .find('\n')
            .map_or(self.source.len(), |i| range.end + i + 1);
        let full_line = self.source[start..range.start].trim().is_empty()
            && self.source[range.end..end].trim().is_empty();
        let range = if full_line { start..end } else { range };
        let mut retained = String::new();
        for line in self.source[range.clone()].split_inclusive('\n') {
            if line.trim().is_empty() {
                retained.push_str(line);
            } else if let Some(comment) = toml_parser::Source::new(line)
                .lex()
                .find(|t| t.kind() == toml_parser::lexer::TokenKind::Comment)
            {
                retained.push_str(&line[line[..comment.span().start()].trim_end().len()..]);
            }
        }
        self.changes.push((range, retained));
    }

    fn apply(mut self) -> Result<String> {
        self.changes.sort_by_key(|(range, _)| range.start);
        let mut result = String::new();
        let mut end = 0;
        for (range, replacement) in self.changes {
            if range.start >= end {
                result.push_str(&self.source[end..range.start]);
            } else {
                ensure!(replacement.is_empty(), "overlapping ratchet edits");
            }
            result.push_str(&replacement);
            end = end.max(range.end);
        }
        result.push_str(&self.source[end..]);
        Ok(result)
    }
}
