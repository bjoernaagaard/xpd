//! Workspace-level codemods for `untangle/*` findings (`default-argument`, `unreferenced`,
//! `import-cycle`, `orphaned-module`, `single-use-module`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::files::{ByteEdit, apply_byte_edits};
use crate::fix_safety::Applicability;
use crate::report::Issue;
use crate::rewrite::call_edit::CallEditSpec;
use crate::rewrite::call_edit::apply_call_edit;
use crate::syntax::{Node, Root};

/// One file-level workspace mutation produced by an `untangle/*` codemod.
pub(crate) enum UntangleMutation {
    Edit { path: PathBuf, edits: Vec<ByteEdit> },
    DeleteFile { path: PathBuf },
}

/// One planned `untangle/*` fix with its rule ID and resulting file mutations.
pub(crate) struct PlannedUntangle {
    pub(crate) rule: String,
    pub(crate) mutations: Vec<UntangleMutation>,
}

fn edits_accepted(src: &str, edits: Vec<ByteEdit>) -> bool {
    let next = apply_byte_edits(src, edits);
    next != src && crate::syntax::accepts_python_rewrite(src, &next)
}

/// Whether `untangle/default-argument` can strip `kw_name` on `line` of `src`.
pub(crate) fn can_plan_default_argument(src: &str, line: usize, kw_name: &str) -> bool {
    let tree = crate::syntax::parse(src);
    fix_default_argument(&tree, line, kw_name).is_some_and(|edits| edits_accepted(src, edits))
}

/// Whether `untangle/import-cycle` has a `TYPE_CHECKING`-eligible edge among `candidates`.
pub(crate) fn can_plan_import_cycle(candidates: &[(&str, Option<usize>)]) -> bool {
    candidates.iter().any(|(src, line)| {
        let tree = crate::syntax::parse(src);
        fix_type_checking_import_cycle(&tree, *line).is_some_and(|edits| edits_accepted(src, edits))
    })
}

/// Whether `untangle/single-use-module` can safely fold `helper_path` into its sole importer.
pub(crate) fn can_plan_single_use_module(
    root: &Path,
    helper_path: &Path,
    helper_src: &str,
    files: &[PathBuf],
    sources: &[Option<String>],
) -> bool {
    let abs_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let helper_abs = std::fs::canonicalize(root.join(helper_path))
        .unwrap_or_else(|_| abs_root.join(helper_path));
    let Some(helper_dotted) = module_dotted_path(&abs_root, &helper_abs) else {
        return false;
    };
    let leaf = helper_dotted
        .rsplit('.')
        .next()
        .unwrap_or(helper_dotted.as_str());
    let helper_tree = crate::syntax::parse(helper_src);
    let mut parsed_sources = BTreeMap::new();
    for (file, src) in files.iter().zip(sources.iter()) {
        let Some(text) = src.as_deref() else {
            continue;
        };
        if !text.contains(leaf) && !text.contains("from .") {
            continue;
        }
        let abs = std::fs::canonicalize(root.join(file)).unwrap_or_else(|_| abs_root.join(file));
        if abs == helper_abs {
            continue;
        }
        parsed_sources.insert(abs, crate::syntax::parse(text));
    }
    let touched = BTreeSet::new();
    let Some(mutations) = fix_single_use_module(
        &abs_root,
        &parsed_sources,
        &helper_abs,
        &helper_tree,
        &touched,
    ) else {
        return false;
    };
    mutations.into_iter().all(|m| match m {
        UntangleMutation::Edit { path, edits } => parsed_sources
            .get(&path)
            .is_some_and(|before| edits_accepted(before.source(), edits)),
        UntangleMutation::DeleteFile { .. } => true,
    })
}

/// Plans deterministic Python workspace mutations for `untangle/*` issues reported by Stage B.
pub(crate) fn plan_untangle_mutations(
    root: &Path,
    sources: &BTreeMap<PathBuf, Root>,
    selected: &BTreeSet<PathBuf>,
    issues: &[Issue],
    allowed: Applicability,
) -> Vec<PlannedUntangle> {
    let mut out = Vec::new();
    let mut exclusive_files: BTreeSet<PathBuf> = BTreeSet::new();
    let mut batched_edits: BTreeMap<PathBuf, Vec<(String, ByteEdit)>> = BTreeMap::new();
    for issue in issues {
        if issue.id.package() != "untangle" {
            continue;
        }
        let abs = std::fs::canonicalize(root.join(&issue.file))
            .unwrap_or_else(|_| root.join(&issue.file));
        if (!selected.is_empty() && !selected.contains(&abs)) || exclusive_files.contains(&abs) {
            continue;
        }
        let Some(tree) = sources.get(&abs) else {
            continue;
        };
        let line = issue.position.map_or(1, |p| p.line);
        let rule_id = issue.id.to_string();
        match issue.id.name() {
            "default-argument" => {
                if let Some(kw_name) = issue.symbol.as_deref()
                    && let Some(edits) = fix_default_argument(tree, line, kw_name)
                    && edits_accepted(tree.source(), edits.clone())
                {
                    push_non_overlapping(&mut batched_edits, &abs, &rule_id, edits);
                }
            }
            "import-cycle" if allowed >= Applicability::Unsafe => {
                let ctx = UntanglePlanCtx {
                    root,
                    sources,
                    selected,
                    batched_edits: &batched_edits,
                };
                if let Some(planned) =
                    plan_import_cycle_mutation(&ctx, issue, &abs, &rule_id, &mut exclusive_files)
                {
                    out.push(planned);
                }
            }
            "single-use-module"
                if allowed >= Applicability::Unsafe && !batched_edits.contains_key(&abs) =>
            {
                if let Some(planned) = plan_single_use_mutation(
                    root,
                    sources,
                    &abs,
                    tree,
                    &rule_id,
                    &mut exclusive_files,
                    &batched_edits,
                ) {
                    out.push(planned);
                }
            }
            _ => {}
        }
    }
    flush_batched_edits(batched_edits, &mut out);
    out
}

struct UntanglePlanCtx<'a> {
    root: &'a Path,
    sources: &'a BTreeMap<PathBuf, Root>,
    selected: &'a BTreeSet<PathBuf>,
    batched_edits: &'a BTreeMap<PathBuf, Vec<(String, ByteEdit)>>,
}

fn plan_import_cycle_mutation(
    ctx: &UntanglePlanCtx<'_>,
    issue: &Issue,
    abs: &Path,
    rule_id: &str,
    exclusive_files: &mut BTreeSet<PathBuf>,
) -> Option<PlannedUntangle> {
    let mut candidates = vec![(abs.to_path_buf(), issue.position.map(|p| p.line))];
    for rel in &issue.related {
        let rel_abs = std::fs::canonicalize(ctx.root.join(&rel.file))
            .unwrap_or_else(|_| ctx.root.join(&rel.file));
        candidates.push((rel_abs, rel.position.map(|p| p.line)));
    }
    for (cand_abs, cand_line) in candidates {
        if (!ctx.selected.is_empty() && !ctx.selected.contains(&cand_abs))
            || exclusive_files.contains(&cand_abs)
            || ctx.batched_edits.contains_key(&cand_abs)
        {
            continue;
        }
        let Some(cand_tree) = ctx.sources.get(&cand_abs) else {
            continue;
        };
        if let Some(edits) = fix_type_checking_import_cycle(cand_tree, cand_line)
            && edits_accepted(cand_tree.source(), edits.clone())
        {
            exclusive_files.insert(cand_abs.clone());
            return Some(PlannedUntangle {
                rule: rule_id.to_owned(),
                mutations: vec![UntangleMutation::Edit {
                    path: cand_abs,
                    edits,
                }],
            });
        }
    }
    None
}

fn plan_single_use_mutation(
    root: &Path,
    sources: &BTreeMap<PathBuf, Root>,
    abs: &Path,
    tree: &Root,
    rule_id: &str,
    exclusive_files: &mut BTreeSet<PathBuf>,
    batched_edits: &BTreeMap<PathBuf, Vec<(String, ByteEdit)>>,
) -> Option<PlannedUntangle> {
    let mutations = fix_single_use_module(root, sources, abs, tree, exclusive_files)?;
    let touches_batched = mutations.iter().any(|m| match m {
        UntangleMutation::Edit { path, .. } | UntangleMutation::DeleteFile { path } => {
            batched_edits.contains_key(path)
        }
    });
    if touches_batched {
        return None;
    }
    let all_valid = mutations.iter().all(|m| match m {
        UntangleMutation::Edit { path, edits } => sources
            .get(path)
            .is_some_and(|before| edits_accepted(before.source(), edits.clone())),
        UntangleMutation::DeleteFile { .. } => true,
    });
    if !all_valid {
        return None;
    }
    for m in &mutations {
        match m {
            UntangleMutation::Edit { path, .. } | UntangleMutation::DeleteFile { path } => {
                exclusive_files.insert(path.clone());
            }
        }
    }
    Some(PlannedUntangle {
        rule: rule_id.to_owned(),
        mutations,
    })
}

fn flush_batched_edits(
    batched_edits: BTreeMap<PathBuf, Vec<(String, ByteEdit)>>,
    out: &mut Vec<PlannedUntangle>,
) {
    for (path, items) in batched_edits {
        let mut by_rule: BTreeMap<String, Vec<ByteEdit>> = BTreeMap::new();
        for (rule, edit) in items {
            by_rule.entry(rule).or_default().push(edit);
        }
        let mut all_edits = Vec::new();
        let mut primary_rule = String::new();
        for (rule, edits) in by_rule {
            if primary_rule.is_empty() {
                primary_rule = rule;
            }
            all_edits.extend(edits);
        }
        if !all_edits.is_empty() {
            out.push(PlannedUntangle {
                rule: primary_rule,
                mutations: vec![UntangleMutation::Edit {
                    path,
                    edits: all_edits,
                }],
            });
        }
    }
}

fn push_non_overlapping(
    batched: &mut BTreeMap<PathBuf, Vec<(String, ByteEdit)>>,
    path: &Path,
    rule_id: &str,
    edits: Vec<ByteEdit>,
) {
    let entry = batched.entry(path.to_path_buf()).or_default();
    let overlaps = edits.iter().any(|cand| {
        entry
            .iter()
            .any(|(_, existing)| cand.start < existing.end && existing.start < cand.end)
    });
    if !overlaps {
        for edit in edits {
            entry.push((rule_id.to_owned(), edit));
        }
    }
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

/// The edit that strips `kw_name` from the one call on `line` that passes it.
///
/// The finding names only a line and a keyword. When two calls on that line pass the
/// keyword, as in `np.sum(np.stack(xs, axis=0), axis=0)`, the default may belong to either
/// one, so this returns `None` and the finding keeps its plan instead of losing the wrong
/// keyword.
fn fix_default_argument(tree: &Root, line: usize, kw_name: &str) -> Option<Vec<ByteEdit>> {
    let src = tree.source();
    let span = line_range(src, line)?;
    let spec = CallEditSpec {
        delete_kwarg: vec![kw_name.to_owned()],
        ..CallEditSpec::default()
    };
    let root = tree.root();
    let mut candidates = root.dfs().filter(|node| {
        node.kind() == "call"
            && node.field("arguments").is_some_and(|arguments| {
                arguments.children().any(|arg| {
                    arg.kind() == "keyword_argument"
                        && arg.range().start >= span.start
                        && arg.range().start < span.end
                        && arg.field("name").is_some_and(|n| n.text() == kw_name)
                })
            })
    });
    let node = candidates.next()?;
    if candidates.next().is_some() {
        return None;
    }
    let leaf = crate::python_ast::called_method_name(&node).or_else(|| {
        node.field("function")
            .map(|f| f.text().rsplit('.').next().unwrap_or("").to_owned())
    });
    if leaf
        .as_deref()
        .is_some_and(|name| crate::untangle::is_explicit_default_kwarg(name, kw_name))
    {
        return None;
    }
    let reps = apply_call_edit(&spec, &node, src)?;
    Some(
        reps.into_iter()
            .map(|r| ByteEdit {
                start: r.range.start,
                end: r.range.end,
                replacement: r.text,
            })
            .collect(),
    )
}

pub(crate) fn fix_unreferenced_def(tree: &Root, line: usize) -> Option<Vec<ByteEdit>> {
    let src = tree.source();
    let span = line_range(src, line)?;
    for child in tree.root().children() {
        let is_def = matches!(
            child.kind().as_ref(),
            "function_definition"
                | "class_definition"
                | "decorated_definition"
                | "expression_statement"
        );
        if !is_def {
            continue;
        }
        if child.range().start <= span.start && child.range().end >= span.start
            || child.range().start >= span.start && child.range().start < span.end
        {
            let mut end = child.range().end;
            while src.as_bytes().get(end) == Some(&b'\n') {
                end += 1;
            }
            return Some(vec![ByteEdit {
                start: child.range().start,
                end,
                replacement: String::new(),
            }]);
        }
    }
    None
}

fn fix_type_checking_import_cycle(tree: &Root, line: Option<usize>) -> Option<Vec<ByteEdit>> {
    let src = tree.source();
    let span = line.and_then(|l| line_range(src, l));
    let import_stmt = tree.root().children().find(|n| {
        if !matches!(
            n.kind().as_ref(),
            "import_statement" | "import_from_statement"
        ) {
            return false;
        }
        if let Some(ref s) = span
            && !(n.range().start >= s.start && n.range().start < s.end)
        {
            return false;
        }
        let imported = imported_identifiers(n);
        !imported.is_empty() && all_uses_in_annotations(tree, n, &imported)
    })?;
    let mut edits = Vec::new();
    let future_pos = future_import_offset(tree, src);
    let mut prefix_insert = String::new();
    let has_future_annotations = tree.root().children().any(|n| {
        n.kind() == "future_import_statement"
            && n.field_children("name")
                .any(|item| item.text() == "annotations")
    });
    if !has_future_annotations {
        prefix_insert.push_str("from __future__ import annotations\n");
    }
    let has_type_checking_import = tree.root().children().any(|n| {
        n.kind() == "import_from_statement"
            && n.field_children("name").any(|item| {
                item.field("alias").unwrap_or_else(|| item.clone()).text() == "TYPE_CHECKING"
            })
    });
    if !has_type_checking_import {
        prefix_insert.push_str("from typing import TYPE_CHECKING\n");
    }
    if !prefix_insert.is_empty() {
        edits.push(ByteEdit {
            start: future_pos,
            end: future_pos,
            replacement: prefix_insert,
        });
    }
    let text = &src[import_stmt.range()];
    let indented = text
        .lines()
        .map(|l| {
            if l.is_empty() {
                String::new()
            } else {
                format!("    {l}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    edits.push(ByteEdit {
        start: import_stmt.range().start,
        end: import_stmt.range().end,
        replacement: format!("if TYPE_CHECKING:\n{indented}"),
    });
    Some(edits)
}

fn future_import_offset(tree: &Root, src: &str) -> usize {
    let mut offset = if src.starts_with('\u{feff}') { 3 } else { 0 };
    let mut saw_non_comment = false;
    for child in tree.root().children() {
        match child.kind().as_ref() {
            "comment" => {
                if !saw_non_comment {
                    let end = child.range().end;
                    offset = src[end..].find('\n').map_or(src.len(), |d| end + d + 1);
                }
            }
            "expression_statement"
                if !saw_non_comment
                    && child.named_children().next().is_some_and(|n| {
                        matches!(n.kind().as_ref(), "string" | "concatenated_string")
                    }) =>
            {
                saw_non_comment = true;
                let end = child.range().end;
                offset = src[end..].find('\n').map_or(src.len(), |d| end + d + 1);
            }
            "future_import_statement" => {
                saw_non_comment = true;
                let end = child.range().end;
                offset = src[end..].find('\n').map_or(src.len(), |d| end + d + 1);
            }
            _ => break,
        }
    }
    offset
}

fn imported_identifiers(stmt: &Node<'_>) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for child in stmt.field_children("name") {
        if child.kind() == "aliased_import" {
            if let Some(alias) = child.field("alias") {
                out.insert(alias.text().into_owned());
            }
        } else if child.kind() == "dotted_name" || child.kind() == "identifier" {
            let txt = child.text();
            if let Some(leaf) = txt.rsplit('.').next() {
                out.insert(leaf.to_owned());
            }
        }
    }
    out
}

fn all_uses_in_annotations(tree: &Root, import_stmt: &Node<'_>, names: &BTreeSet<String>) -> bool {
    let skip = import_stmt.range();
    let mut saw_use = false;
    for ident in tree.root().dfs() {
        if ident.kind() != "identifier"
            || skip.contains(&ident.range().start)
            || !names.contains(ident.text().as_ref())
        {
            continue;
        }
        let in_type = ident.ancestors().any(|a| a.kind() == "type");
        if !in_type {
            return false;
        }
        saw_use = true;
    }
    saw_use
}

fn module_dotted_path(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?.with_extension("");
    let mut parts: Vec<&str> = rel
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect();
    if parts.last() == Some(&"__init__") {
        parts.pop();
    }
    (!parts.is_empty()).then(|| parts.join("."))
}

fn import_targets_module(
    root: &Path,
    caller_path: &Path,
    module_text: &str,
    helper_dotted: &str,
) -> bool {
    if module_text == helper_dotted {
        return true;
    }
    let dots = module_text.bytes().take_while(|b| *b == b'.').count();
    if dots == 0 {
        return false;
    }
    let rest = &module_text[dots..];
    let mut dir = caller_path.parent();
    for _ in 1..dots {
        dir = dir.and_then(Path::parent);
    }
    let Some(base_dir) = dir else {
        return false;
    };
    let candidate = if rest.is_empty() {
        base_dir.to_path_buf()
    } else {
        let mut p = base_dir.to_path_buf();
        for seg in rest.split('.') {
            p.push(seg);
        }
        p
    };
    let Ok(rel) = candidate.strip_prefix(root) else {
        return false;
    };
    let parts: Vec<&str> = rel
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect();
    !parts.is_empty() && parts.join(".") == helper_dotted
}

fn fix_single_use_module(
    root: &Path,
    sources: &BTreeMap<PathBuf, Root>,
    helper_path: &Path,
    helper_tree: &Root,
    touched: &BTreeSet<PathBuf>,
) -> Option<Vec<UntangleMutation>> {
    let helper_dotted = module_dotted_path(root, helper_path)?;
    let mut importers: Vec<(&Path, &Root, Node<'_>)> = Vec::new();
    for (path, tree) in sources {
        if path == helper_path || touched.contains(path) {
            continue;
        }
        for child in tree.root().children() {
            if child.kind() == "import_from_statement"
                && child.field("module_name").is_some_and(|m| {
                    import_targets_module(root, path, m.text().as_ref(), &helper_dotted)
                })
            {
                importers.push((path.as_path(), tree, child));
            }
        }
    }
    if importers.len() != 1 {
        return None;
    }
    let (caller_path, caller_tree, import_stmt) = importers.pop()?;
    if caller_tree
        .root()
        .dfs()
        .any(|n| n.kind() == "wildcard_import")
        || helper_tree
            .root()
            .dfs()
            .any(|n| n.kind() == "wildcard_import")
    {
        return None;
    }
    let helper_defs = top_level_defined_names(helper_tree);
    let caller_defs = top_level_defined_names(caller_tree);
    if helper_defs.is_empty() || !helper_defs.is_disjoint(&caller_defs) {
        return None;
    }
    let mut end = import_stmt.range().end;
    if caller_tree.source().as_bytes().get(end) == Some(&b'\n') {
        end += 1;
    }
    let inline_text = format!("\n{}\n", helper_tree.source().trim());
    let caller_end = caller_tree.source().len();
    Some(vec![
        UntangleMutation::Edit {
            path: caller_path.to_path_buf(),
            edits: vec![
                ByteEdit {
                    start: import_stmt.range().start,
                    end,
                    replacement: String::new(),
                },
                ByteEdit {
                    start: caller_end,
                    end: caller_end,
                    replacement: inline_text,
                },
            ],
        },
        UntangleMutation::DeleteFile {
            path: helper_path.to_path_buf(),
        },
    ])
}

fn top_level_defined_names(tree: &Root) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for child in tree.root().children() {
        let target = if child.kind() == "decorated_definition" {
            child.named_children().find(|n| {
                matches!(
                    n.kind().as_ref(),
                    "function_definition" | "class_definition"
                )
            })
        } else {
            Some(child)
        };
        if let Some(node) = target {
            if let Some(name) = node.field("name") {
                out.insert(name.text().into_owned());
            } else if node.kind() == "expression_statement"
                && let Some(assign) = node
                    .named_children()
                    .next()
                    .filter(|n| n.kind() == "assignment")
                && let Some(left) = assign.field("left").filter(|l| l.kind() == "identifier")
            {
                out.insert(left.text().into_owned());
            }
        }
    }
    out
}
