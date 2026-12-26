//! Loop-collapse autofix for Python repeated-block findings.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use crate::syntax::Node;
use crate::text_edit::{self, Replacement};

/// Fewest repeated occurrences of a structurally identical statement group to flag.
const MIN_REPEATED_GROUPS: usize = 3;
/// Fewest statements per repeated group so replacing `k` groups (`k >= 3`) with `derived = {}`
/// plus one `for` loop (`2 + s` statements) is strictly shorter than the `k * s` statements replaced.
const MIN_GROUP_STATEMENTS: usize = 2;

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

fn splice_non_overlapping(raw: &str, mut edits: Vec<Replacement>) -> Option<String> {
    edits.sort_by_key(|edit| edit.range.start);
    if edits
        .windows(2)
        .any(|window| window[0].range.end > window[1].range.start)
    {
        return None;
    }
    let refs: Vec<&Replacement> = edits.iter().collect();
    Some(text_edit::splice(raw, &refs))
}

fn rewrite_string_affix_block(
    group_stmts: &[Node<'_>],
    template_start: usize,
    template_end: usize,
    first_part: &str,
    source: &str,
) -> Option<String> {
    let raw = &source[template_start..template_end];
    let mut edits = Vec::new();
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
            edits.push(Replacement {
                range: r.start - template_start..r.end - template_start,
                text: repl,
            });
        }
    }
    if edits.is_empty() {
        return None;
    }
    let out = splice_non_overlapping(raw, edits)?;
    (!out.contains(first_part)).then_some(out)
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
    let mut edits = Vec::new();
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
                edits.push(Replacement {
                    range: r.start - base..r.end - base,
                    text: format!("f{quote}{replaced}{quote}"),
                });
            }
        } else if child.kind() == "identifier" && local_names.contains(child.text().as_ref()) {
            let suffix = child.text().strip_prefix(prefix)?.to_owned();
            let r = child.range();
            edits.push(Replacement {
                range: r.start - base..r.end - base,
                text: format!("derived[f\"{{part}}_{suffix}\"]"),
            });
        }
    }
    let out = splice_non_overlapping(raw, edits)?;
    (!out.contains(prefix)).then_some(out)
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
    node.text().contains('{') && node.dfs().any(|part| part.kind() == "interpolation")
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
    let skel_pos = skeleton.len();
    skeleton.push((node.kind_id(), 0));
    let mut child_count = 0usize;
    for child in node.children() {
        if child.kind().contains("comment") {
            continue;
        }
        child_count += 1;
        visit_statement(&child, skeleton, leaves);
    }
    skeleton[skel_pos].1 = child_count;
    if child_count == 0 {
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
    let raw_stmts: Vec<Node<'_>> = block
        .named_children()
        .enumerate()
        .filter(|(index, child)| {
            !(child.kind().contains("comment") || *index == 0 && is_docstring_statement(child))
        })
        .map(|(_, child)| child)
        .collect();
    let total = raw_stmts.len();
    if total < MIN_REPEATED_GROUPS * MIN_GROUP_STATEMENTS {
        return None;
    }
    let stmts: Vec<StmtTokens> = raw_stmts.iter().map(tokenize_statement).collect();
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

#[cfg(test)]
mod tests {
    use super::repeated_block_fix;
    use crate::syntax;

    fn apply_first_func_fix(source: &str) -> String {
        let root = syntax::parse(source);
        let func = root
            .root()
            .dfs()
            .find(|node| node.kind() == "function_definition")
            .expect("function_definition");
        let edits = repeated_block_fix(&func, source).expect("repeated_block_fix edit");
        let refs: Vec<&_> = edits.iter().collect();
        crate::text_edit::splice(source, &refs)
    }

    #[test]
    fn repeated_block_fix_collapses_string_affixes_and_assign_echoes() {
        let affix_src = "\
def build(df, out):
    out['alpha_mean'] = df['alpha_val'].mean()
    out['alpha_std'] = df['alpha_val'].std()
    out['beta_mean'] = df['beta_val'].mean()
    out['beta_std'] = df['beta_val'].std()
    out['gamma_mean'] = df['gamma_val'].mean()
    out['gamma_std'] = df['gamma_val'].std()
";
        let affix_fixed = apply_first_func_fix(affix_src);
        assert!(
            affix_fixed.contains("for part in (\"alpha\", \"beta\", \"gamma\"):"),
            "{affix_fixed}"
        );
        assert!(
            affix_fixed.contains("out[f'{part}_mean'] = df[f'{part}_val'].mean()"),
            "{affix_fixed}"
        );

        let echo_src = "\
def build(df):
    alpha_mean = df['alpha_val'].mean()
    alpha_std = df['alpha_val'].std() + alpha_mean
    beta_mean = df['beta_val'].mean()
    beta_std = df['beta_val'].std() + beta_mean
    gamma_mean = df['gamma_val'].mean()
    gamma_std = df['gamma_val'].std() + gamma_mean
    return df.assign(
        alpha_mean=alpha_mean,
        alpha_std=alpha_std,
        beta_mean=beta_mean,
        beta_std=beta_std,
        gamma_mean=gamma_mean,
        gamma_std=gamma_std,
    )
";
        let echo_fixed = apply_first_func_fix(echo_src);
        assert!(echo_fixed.contains("derived = {}"), "{echo_fixed}");
        assert!(
            echo_fixed.contains(
                "derived[f\"{part}_std\"] = df[f'{part}_val'].std() + derived[f\"{part}_mean\"]"
            ),
            "{echo_fixed}"
        );
        assert!(
            echo_fixed.contains("return df.assign(**derived)"),
            "{echo_fixed}"
        );
    }
}
