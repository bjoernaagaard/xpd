//! Workspace-level codemods for `untangle/*` findings (`default-argument`, `unreferenced`,
//! `import-cycle`, `orphaned-module`, `single-use-module`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::call_edit::CallEditSpec;
use super::call_edit::apply_call_edit;
use super::files::ByteEdit;
use super::plan_apply::find_import_offset;
use crate::report::Issue;
use crate::syntax::{Node, Root};

/// One file-level workspace mutation produced by an `untangle/*` codemod.
pub(crate) enum UntangleMutation {
    Edit { path: PathBuf, edits: Vec<ByteEdit> },
    DeleteFile { path: PathBuf },
}

/// Plans deterministic Python workspace mutations for `untangle/*` issues reported by Stage B.
pub(crate) fn plan_untangle_mutations(
    root: &Path,
    sources: &BTreeMap<PathBuf, Root>,
    issues: &[Issue],
) -> Vec<UntangleMutation> {
    let mut out = Vec::new();
    let mut touched_files: BTreeSet<PathBuf> = BTreeSet::new();
    for issue in issues {
        if issue.id.package() != "untangle" {
            continue;
        }
        let abs = std::fs::canonicalize(root.join(&issue.file))
            .unwrap_or_else(|_| root.join(&issue.file));
        if touched_files.contains(&abs) {
            continue;
        }
        let Some(tree) = sources.get(&abs) else {
            continue;
        };
        let line = issue.position.map_or(1, |p| p.line);
        match issue.id.name() {
            "default-argument" => {
                if let Some(edits) = fix_default_argument(tree, line, &issue.message) {
                    touched_files.insert(abs.clone());
                    out.push(UntangleMutation::Edit { path: abs, edits });
                }
            }
            "unreferenced" => {
                if let Some(edits) = fix_unreferenced_def(tree, line) {
                    touched_files.insert(abs.clone());
                    out.push(UntangleMutation::Edit { path: abs, edits });
                }
            }
            "import-cycle" => {
                if let Some(edits) = fix_type_checking_import_cycle(tree, line) {
                    touched_files.insert(abs.clone());
                    out.push(UntangleMutation::Edit { path: abs, edits });
                }
            }
            "orphaned-module" => {
                touched_files.insert(abs.clone());
                out.push(UntangleMutation::DeleteFile { path: abs });
            }
            "single-use-module" => {
                if let Some(mut mutations) =
                    fix_single_use_module(root, sources, &abs, tree, &touched_files)
                {
                    touched_files.insert(abs);
                    out.append(&mut mutations);
                }
            }
            _ => {}
        }
    }
    out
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

fn fix_default_argument(tree: &Root, line: usize, message: &str) -> Option<Vec<ByteEdit>> {
    let src = tree.source();
    let span = line_range(src, line)?;
    let kw_name = extract_backtick_kwarg(message)?;
    let spec = CallEditSpec {
        delete_kwarg: vec![kw_name.to_owned()],
        ..CallEditSpec::default()
    };
    for node in tree.root().dfs() {
        if node.kind() != "call"
            || node.range().start < span.start
            || node.range().start >= span.end
        {
            continue;
        }
        if let Some(reps) = apply_call_edit(&spec, &node, src) {
            return Some(
                reps.into_iter()
                    .map(|r| ByteEdit {
                        start: r.range.start,
                        end: r.range.end,
                        replacement: r.text,
                    })
                    .collect(),
            );
        }
    }
    None
}

fn extract_backtick_kwarg(message: &str) -> Option<&str> {
    for part in message.split('`').skip(1).step_by(2) {
        if let Some((name, _)) = part.split_once('=')
            && !name.is_empty()
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Some(name);
        }
    }
    None
}

fn fix_unreferenced_def(tree: &Root, line: usize) -> Option<Vec<ByteEdit>> {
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

fn fix_type_checking_import_cycle(tree: &Root, line: usize) -> Option<Vec<ByteEdit>> {
    let src = tree.source();
    let span = line_range(src, line)?;
    let import_stmt = tree.root().children().find(|n| {
        matches!(
            n.kind().as_ref(),
            "import_statement" | "import_from_statement"
        ) && n.range().start >= span.start
            && n.range().start < span.end
    })?;
    let imported = imported_identifiers(&import_stmt);
    if imported.is_empty() || !all_uses_in_annotations(tree, &import_stmt, &imported) {
        return None;
    }
    let mut edits = Vec::new();
    if !src.contains("from __future__ import annotations") {
        edits.push(ByteEdit {
            start: 0,
            end: 0,
            replacement: "from __future__ import annotations\n".to_owned(),
        });
    }
    if !src.contains("TYPE_CHECKING") {
        let pos = find_import_offset(tree, src);
        edits.push(ByteEdit {
            start: pos,
            end: pos,
            replacement: "from typing import TYPE_CHECKING\n".to_owned(),
        });
    }
    let text = &src[import_stmt.range()];
    edits.push(ByteEdit {
        start: import_stmt.range().start,
        end: import_stmt.range().end,
        replacement: format!("if TYPE_CHECKING:\n    {text}"),
    });
    Some(edits)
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
    }
    true
}

fn fix_single_use_module(
    root: &Path,
    sources: &BTreeMap<PathBuf, Root>,
    helper_path: &Path,
    helper_tree: &Root,
    touched: &BTreeSet<PathBuf>,
) -> Option<Vec<UntangleMutation>> {
    let rel = helper_path.strip_prefix(root).ok()?;
    let stem = rel.file_stem()?.to_str()?;
    let mut importers: Vec<(&PathBuf, &Root, Node<'_>)> = Vec::new();
    for (path, tree) in sources {
        if path == helper_path || touched.contains(path) {
            continue;
        }
        for child in tree.root().children() {
            if child.kind() == "import_from_statement"
                && child.field("module_name").is_some_and(|m| {
                    let txt = m.text();
                    txt == stem || txt.ends_with(&format!(".{stem}"))
                })
            {
                importers.push((path, tree, child));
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
            path: caller_path.clone(),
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
