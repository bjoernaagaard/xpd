//! Proactive Python repeated-block detector wired into `xpd check`.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use std::ops::Range;

use xpd_python::{PyNode, SynField, SynKind};

/// Fewest repeated occurrences of a structurally identical statement group to flag.
const MIN_REPEATED_GROUPS: usize = 3;
/// Fewest statements per repeated group so replacing `k` groups (`k >= 3`) with `derived = {}`
/// plus one `for` loop (`2 + s` statements) is strictly shorter than the `k * s` statements replaced.
const MIN_GROUP_STATEMENTS: usize = 2;
/// Maximum distinct varying parts printed in a `python/repeated-block` message.
const MAX_PARTS_SHOWN: usize = 4;

/// A leaf token captured from a statement for structural comparison.
#[derive(Debug)]
struct LeafToken {
    kind: SynKind,
    text: String,
    may_vary: bool,
}

/// Canonical tree skeleton and tokens for one executable statement.
#[derive(Debug)]
struct StmtTokens {
    skeleton: Vec<(SynKind, usize)>,
    leaves: Vec<LeafToken>,
    fingerprint: u64,
}

/// Best repeated-block match found inside one function.
#[derive(Debug)]
struct RepeatedGroup {
    occurrences: usize,
    group_size: usize,
    parts: Vec<String>,
}

/// Returns the diagnostic message if `func` repeats three or more structurally identical
/// statement groups that differ in one name part.
pub fn repeated_block_message(func: PyNode<'_>) -> Option<String> {
    let body = func.field(SynField::Body)?;
    let mut blocks = Vec::new();
    collect_owned_blocks(body, &mut blocks);
    let mut best: Option<RepeatedGroup> = None;
    for block in blocks {
        if let Some(group) = find_repeated_group_in_block(block) {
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
fn collect_owned_blocks<'r>(node: PyNode<'r>, blocks: &mut Vec<PyNode<'r>>) {
    if node.kind() == SynKind::Block {
        blocks.push(node);
    }
    for child in node.children() {
        if matches!(
            child.kind(),
            SynKind::FunctionDefinition | SynKind::ClassDefinition
        ) {
            continue;
        }
        collect_owned_blocks(child, blocks);
    }
}

/// Whether `statement` is a standalone string expression used as a docstring.
fn is_docstring_statement(statement: PyNode<'_>) -> bool {
    if statement.kind() != SynKind::ExpressionStatement {
        return false;
    }
    let Some(value) = statement.named_children().next() else {
        return false;
    };
    matches!(value.kind(), SynKind::String | SynKind::ConcatenatedString)
        && !has_interpolation(value)
}

/// Whether `node` contains an f-string `interpolation` descendant.
fn has_interpolation(node: PyNode<'_>) -> bool {
    node.text().contains('{') && node.dfs().any(|part| part.kind() == SynKind::Interpolation)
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
fn identifier_may_vary(node: PyNode<'_>) -> bool {
    let Some(parent) = node.parent() else {
        return true;
    };
    match parent.kind() {
        SynKind::Call => parent
            .field(SynField::Function)
            .is_none_or(|callee| callee.index() != node.index()),
        SynKind::Attribute => parent
            .field(SynField::Attribute)
            .is_none_or(|attr| attr.index() != node.index()),
        SynKind::KeywordArgument => parent
            .field(SynField::Name)
            .is_none_or(|name| name.index() != node.index()),
        _ => true,
    }
}

/// Walks `node` to populate `skeleton` and `leaves`.
fn visit_statement(
    node: PyNode<'_>,
    skeleton: &mut Vec<(SynKind, usize)>,
    leaves: &mut Vec<LeafToken>,
) {
    let kind = node.kind();
    if kind == SynKind::Comment {
        return;
    }
    if kind == SynKind::String && !has_interpolation(node) {
        skeleton.push((node.kind(), 0));
        leaves.push(LeafToken {
            kind: node.kind(),
            text: unquote_string(node.text()),
            may_vary: true,
        });
        return;
    }
    let skel_pos = skeleton.len();
    skeleton.push((node.kind(), 0));
    let mut child_count = 0usize;
    for child in node.children() {
        if child.kind() == SynKind::Comment {
            continue;
        }
        child_count += 1;
        visit_statement(child, skeleton, leaves);
    }
    skeleton[skel_pos].1 = child_count;
    if child_count == 0 {
        let may_vary = match kind {
            SynKind::Identifier => identifier_may_vary(node),
            SynKind::StringContent => true,
            _ => false,
        };
        leaves.push(LeafToken {
            kind: node.kind(),
            text: node.text().to_owned(),
            may_vary,
        });
    }
}

/// Builds the structural representation and fingerprint of one statement.
fn tokenize_statement(statement: PyNode<'_>) -> StmtTokens {
    let mut skeleton = Vec::new();
    let mut leaves = Vec::new();
    visit_statement(statement, &mut skeleton, &mut leaves);
    let mut hasher = DefaultHasher::new();
    skeleton.hash(&mut hasher);
    for leaf in &leaves {
        leaf.kind.hash(&mut hasher);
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
            left.kind == right.kind
                && left.may_vary == right.may_vary
                && (left.may_vary || left.text == right.text)
        })
}

/// Scans one `block` for the strongest repeated statement group differing in one name part.
fn find_repeated_group_in_block(block: PyNode<'_>) -> Option<RepeatedGroup> {
    let raw_stmts: Vec<PyNode<'_>> = block
        .named_children()
        .enumerate()
        .filter(|(index, child)| {
            !(child.kind() == SynKind::Comment || *index == 0 && is_docstring_statement(*child))
        })
        .map(|(_, child)| child)
        .collect();
    let total = raw_stmts.len();
    if total < MIN_REPEATED_GROUPS * MIN_GROUP_STATEMENTS {
        return None;
    }
    let stmts: Vec<StmtTokens> = raw_stmts.into_iter().map(tokenize_statement).collect();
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

/// Base class names whose subclasses declare schemas, enums, exceptions, protocols, or data types.
const EXCLUDED_SUBCLASS_BASES: &[&str] = &[
    "ABC",
    "ABCMeta",
    "BaseException",
    "BaseModel",
    "BaseSettings",
    "Enum",
    "Exception",
    "Flag",
    "Generic",
    "IntEnum",
    "IntFlag",
    "Meta",
    "NamedTuple",
    "Namespace",
    "Protocol",
    "Signature",
    "SimpleNamespace",
    "StrEnum",
    "TestCase",
    "TypedDict",
    "UserDict",
    "UserList",
    "UserString",
    "Warning",
    "bytes",
    "dict",
    "float",
    "int",
    "list",
    "object",
    "set",
    "str",
    "tuple",
];

/// Suffixes indicating schema, exception, protocol, or framework marker classes.
const EXCLUDED_SUBCLASS_SUFFIXES: &[&str] = &[
    "ABC",
    "Enum",
    "Error",
    "Exception",
    "Meta",
    "Mixin",
    "Model",
    "NamedTuple",
    "Protocol",
    "Schema",
    "Signature",
    "TestCase",
    "TypedDict",
    "Warning",
];

fn is_excluded_class_ident(name: &str) -> bool {
    let leaf = name.rsplit('.').next().unwrap_or(name);
    EXCLUDED_SUBCLASS_BASES.contains(&leaf)
        || EXCLUDED_SUBCLASS_SUFFIXES
            .iter()
            .any(|suffix| leaf.ends_with(suffix))
}

/// Extracts the sole non-keyword superclass name of a `class_definition`, if it is a normal base.
fn single_non_excluded_base(class_node: PyNode<'_>) -> Option<String> {
    let supers = class_node.field(SynField::Superclasses)?;
    let mut base_name: Option<String> = None;
    for child in supers.named_children() {
        let kind = child.kind();
        if kind == SynKind::Comment || kind == SynKind::KeywordArgument {
            continue;
        }
        if base_name.is_some() {
            return None;
        }
        let text = child.text();
        let trimmed = text.split('[').next().unwrap_or(text).trim();
        if trimmed.is_empty() || is_excluded_class_ident(trimmed) {
            return None;
        }
        base_name = Some(trimmed.to_owned());
    }
    base_name
}

/// Descriptor/schema call names that define ORM, Pydantic, Marshmallow, attrs, or `DSPy` fields.
const SCHEMA_DESCRIPTOR_CALLS: &[&str] = &[
    "Argument",
    "Column",
    "Field",
    "ForeignKey",
    "InputField",
    "Nested",
    "Option",
    "OutputField",
    "Param",
    "PrivateAttr",
    "attrib",
    "field",
    "ib",
    "mapped_column",
    "relationship",
];

fn is_schema_descriptor_rhs(rhs: PyNode<'_>) -> bool {
    if rhs.kind() != SynKind::Call {
        return false;
    }
    let Some(func) = rhs.field(SynField::Function) else {
        return false;
    };
    let text = func.text();
    let leaf = text.rsplit('.').next().unwrap_or(text);
    SCHEMA_DESCRIPTOR_CALLS.contains(&leaf)
        || text.starts_with("fields.")
        || text.starts_with("sa.")
        || text.starts_with("db.")
        || text.starts_with("models.")
}

/// Whether `stmt` is an unannotated class attribute default assignment (`name = val`) that is not
/// a schema/ORM field descriptor.
fn is_default_attr_assignment(stmt: PyNode<'_>) -> Option<bool> {
    if stmt.kind() != SynKind::ExpressionStatement {
        return None;
    }
    let inner = stmt.named_children().next()?;
    if inner.kind() != SynKind::Assignment {
        return None;
    }
    if inner.field(SynField::Type).is_some() {
        return None;
    }
    let rhs = inner.field(SynField::Right)?;
    if is_schema_descriptor_rhs(rhs) {
        return None;
    }
    let left = inner.field(SynField::Left)?;
    if left.kind() != SynKind::Identifier {
        return None;
    }
    let name = left.text();
    Some(!name.starts_with("__"))
}

/// Whether `stmt` is `def __init__(...): super(...).__init__(...)` with no other executable logic.
fn is_super_init_only(stmt: PyNode<'_>) -> bool {
    if stmt.kind() != SynKind::FunctionDefinition {
        return false;
    }
    if stmt
        .field(SynField::Name)
        .is_none_or(|name| name.text() != "__init__")
    {
        return false;
    }
    let Some(body) = stmt.field(SynField::Body) else {
        return false;
    };
    let mut executable: Vec<PyNode<'_>> = Vec::new();
    let mut seen_code = false;
    for child in body.named_children() {
        if child.kind() == SynKind::Comment {
            continue;
        }
        if !seen_code && is_docstring_statement(child) {
            seen_code = true;
            continue;
        }
        seen_code = true;
        executable.push(child);
    }
    let [only] = executable.as_slice() else {
        return false;
    };
    if only.kind() != SynKind::ExpressionStatement {
        return false;
    }
    let Some(call) = only.named_children().next() else {
        return false;
    };
    if call.kind() != SynKind::Call {
        return false;
    }
    let Some(func) = call.field(SynField::Function) else {
        return false;
    };
    if func.kind() != SynKind::Attribute {
        return false;
    }
    if func
        .field(SynField::Attribute)
        .is_none_or(|attr| attr.text() != "__init__")
    {
        return false;
    }
    let Some(object) = func.field(SynField::Object) else {
        return false;
    };
    object.kind() == SynKind::Call
        && object
            .field(SynField::Function)
            .is_some_and(|super_fn| super_fn.text() == "super")
}

/// Returns `(line, span, message)` for every undecorated default-only subclass under `root`.
pub fn default_only_subclass_findings(root: PyNode<'_>) -> Vec<(usize, Range<usize>, String)> {
    let mut findings = Vec::new();
    for node in root.dfs() {
        if node.kind() != SynKind::ClassDefinition {
            continue;
        }
        if node
            .parent()
            .is_some_and(|parent| parent.kind() == SynKind::DecoratedDefinition)
        {
            continue;
        }
        if let Some(message) = default_only_subclass_message(node) {
            findings.push((node.line(), node.range(), message));
        }
    }
    findings
}

/// Returns a diagnostic message when `class_node` subclasses a base only to configure defaults.
fn default_only_subclass_message(class_node: PyNode<'_>) -> Option<String> {
    let class_name = class_node.field(SynField::Name)?.text().to_owned();
    if is_excluded_class_ident(&class_name) {
        return None;
    }
    let base_name = single_non_excluded_base(class_node)?;
    let body = class_node.field(SynField::Body)?;
    let mut has_non_dunder_default = false;
    let mut has_super_init = false;
    let mut seen_code = false;
    for child in body.named_children() {
        let kind = child.kind();
        if kind == SynKind::Comment {
            continue;
        }
        if !seen_code && is_docstring_statement(child) {
            seen_code = true;
            continue;
        }
        seen_code = true;
        if let Some(non_dunder) = is_default_attr_assignment(child) {
            has_non_dunder_default |= non_dunder;
            continue;
        }
        if is_super_init_only(child) {
            has_super_init = true;
            continue;
        }
        return None;
    }
    if !has_non_dunder_default && !has_super_init {
        return None;
    }
    Some(format!(
        "Class `{class_name}` subclasses `{base_name}` only to configure defaults. Instantiate `{base_name}` directly with those arguments instead of adding a wrapper subclass."
    ))
}

const STATICMETHOD_EXCLUDED_BASES: &[&str] = &[
    "ABC",
    "ABCMeta",
    "BaseException",
    "BaseModel",
    "BaseSettings",
    "Enum",
    "Exception",
    "Flag",
    "Generic",
    "IntEnum",
    "IntFlag",
    "IsolatedAsyncioTestCase",
    "NamedTuple",
    "Protocol",
    "RootModel",
    "StrEnum",
    "TestCase",
    "TypedDict",
    "Warning",
];

const STATICMETHOD_EXCLUDED_SUFFIXES: &[&str] = &[
    "ABC",
    "Enum",
    "Error",
    "Exception",
    "Meta",
    "Mixin",
    "NamedTuple",
    "Protocol",
    "Schema",
    "Signature",
    "TestCase",
    "TypedDict",
    "Warning",
];

/// Returns `(line, span, message)` for every undecorated class grouping only `@staticmethod`s.
pub fn staticmethod_namespace_class_findings(
    root: PyNode<'_>,
) -> Vec<(usize, Range<usize>, String)> {
    let mut findings = Vec::new();
    for node in root.dfs() {
        if node.kind() != SynKind::ClassDefinition {
            continue;
        }
        if node
            .parent()
            .is_some_and(|parent| parent.kind() == SynKind::DecoratedDefinition)
        {
            continue;
        }
        if let Some(message) = staticmethod_namespace_class_message(node) {
            findings.push((node.line(), node.range(), message));
        }
    }
    findings
}

fn has_excluded_staticmethod_name(name: &str) -> bool {
    STATICMETHOD_EXCLUDED_BASES.contains(&name)
        || STATICMETHOD_EXCLUDED_SUFFIXES
            .iter()
            .any(|suffix| name.ends_with(suffix))
}

fn staticmethod_namespace_class_message(class_node: PyNode<'_>) -> Option<String> {
    let class_name = class_node.field(SynField::Name)?.text().to_owned();
    if has_excluded_staticmethod_name(&class_name) {
        return None;
    }
    if let Some(supers) = class_node.field(SynField::Superclasses) {
        for base in supers.named_children() {
            let expr = if base.kind() == SynKind::Subscript {
                base.field(SynField::Value)?
            } else {
                base
            };
            let leaf = match expr.kind() {
                SynKind::Identifier => expr.text(),
                SynKind::Attribute => expr.field(SynField::Attribute)?.text(),
                _ => continue,
            };
            if has_excluded_staticmethod_name(leaf) {
                return None;
            }
        }
    }
    let body = class_node.field(SynField::Body)?;
    let mut static_count = 0usize;
    let mut seen_code = false;
    for child in body.named_children() {
        if child.kind() == SynKind::Comment {
            continue;
        }
        if !seen_code && is_docstring_statement(child) {
            seen_code = true;
            continue;
        }
        seen_code = true;
        if !is_staticmethod_def(child) {
            return None;
        }
        static_count += 1;
    }
    if static_count < 2 {
        return None;
    }
    Some(format!(
        "Class `{class_name}` only groups {static_count} `@staticmethod` functions with no instance or class state. Replace it with module-level functions."
    ))
}

fn is_staticmethod_def(node: PyNode<'_>) -> bool {
    if node.kind() != SynKind::DecoratedDefinition {
        return false;
    }
    let Some(def) = node.field(SynField::Definition) else {
        return false;
    };
    if def.kind() != SynKind::FunctionDefinition {
        return false;
    }
    node.children().any(|child| {
        child.kind() == SynKind::Decorator
            && child.named_children().next().is_some_and(|expr| {
                (expr.kind() == SynKind::Identifier && expr.text() == "staticmethod")
                    || (expr.kind() == SynKind::Attribute
                        && expr
                            .field(SynField::Attribute)
                            .is_some_and(|attr| attr.text() == "staticmethod"))
            })
    })
}
