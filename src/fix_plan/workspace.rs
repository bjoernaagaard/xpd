//! Cross-file workspace autofix runner coordinating Python import rewrites and untangle codemods.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::codemod::files::{
    ByteEdit, FileEdit, FileMutation, apply_byte_edits, checked_mutations, collect_python_files,
    write_python_files,
};
use crate::codemod::python_workspace::{Sources, WorkspaceIndex, plan_with_index, project_root};
use crate::codemod::untangle_fixes::{PlannedUntangle, UntangleMutation, plan_untangle_mutations};
use crate::fix_safety::Applicability;
use crate::scan::consent::workspace_consent;
use crate::source::File;
use crate::syntax;
use crate::workspace::Workspace;

pub(crate) fn apply(
    workspace: &Workspace,
    paths: &[PathBuf],
    allowed: Applicability,
) -> Result<usize> {
    let selected = workspace.collect_files(paths)?;
    if selected.is_empty() {
        return Ok(0);
    }
    let root = project_root(&workspace.root, paths)?;
    let original = collect_python_files(&root)?
        .into_iter()
        .map(|p| {
            Ok((
                p.clone(),
                fs::read_to_string(&p).with_context(|| format!("cannot read {}", p.display()))?,
            ))
        })
        .collect::<Result<BTreeMap<_, _>>>()?;
    let mut sources: Sources = {
        use rayon::prelude::*;
        original
            .par_iter()
            .map(|(p, s)| (p.clone(), syntax::parse(s)))
            .collect()
    };
    let selected_abs: BTreeSet<PathBuf> = selected
        .iter()
        .filter_map(|p| fs::canonicalize(workspace.root.join(p)).ok())
        .collect();
    let scope = if paths.iter().any(|p| workspace.root.join(p).is_dir()) {
        crate::untangle::WorkspaceScope::FullProject
    } else {
        crate::untangle::WorkspaceScope::FilesOnly
    };
    let mut fixed = 0usize;
    let deleted = run_workspace_passes(
        workspace,
        &root,
        &selected,
        &selected_abs,
        allowed,
        scope,
        &mut sources,
        &mut |_| {
            fixed += 1;
        },
    )?;
    write_workspace_changes(&root, &original, &sources, &deleted)?;
    Ok(fixed)
}

/// Outcome of in-memory workspace codemod verification (`cargo xtask verify-fixes`).
#[derive(Default)]
pub(crate) struct WorkspaceVerifyReport {
    pub(crate) by_rule: BTreeMap<String, usize>,
    pub(crate) parse_failures: Vec<(PathBuf, String)>,
    pub(crate) idempotence_failures: Vec<(PathBuf, String)>,
}

/// Verifies Python and `untangle/*` workspace codemods purely in memory on `root`.
pub(crate) fn verify_in_memory(
    workspace: &Workspace,
    root: &Path,
    selected: &[PathBuf],
) -> Result<WorkspaceVerifyReport> {
    let original = collect_python_files(root)?
        .into_iter()
        .map(|p| {
            Ok((
                p.clone(),
                fs::read_to_string(&p).with_context(|| format!("cannot read {}", p.display()))?,
            ))
        })
        .collect::<Result<BTreeMap<_, _>>>()?;
    let mut sources: Sources = {
        use rayon::prelude::*;
        original
            .par_iter()
            .map(|(p, s)| (p.clone(), syntax::parse(s)))
            .collect()
    };
    let selected_abs: BTreeSet<PathBuf> = selected
        .iter()
        .filter_map(|p| fs::canonicalize(root.join(p)).ok())
        .collect();
    let mut report = WorkspaceVerifyReport::default();
    let _deleted = run_workspace_passes(
        workspace,
        root,
        selected,
        &selected_abs,
        Applicability::Unsafe,
        crate::untangle::WorkspaceScope::FullProject,
        &mut sources,
        &mut |rule| {
            *report.by_rule.entry(rule.to_owned()).or_default() += 1;
        },
    )?;
    for (path, tree) in &sources {
        let Some(before) = original.get(path) else {
            continue;
        };
        if tree.source() != before && !crate::scan::accepts_rewrite(path, before, tree.source()) {
            let shown = path.strip_prefix(root).unwrap_or(path).to_path_buf();
            report.parse_failures.push((
                shown,
                "workspace codemod produced invalid syntax".to_owned(),
            ));
        }
    }
    let after_first: BTreeMap<PathBuf, String> = sources
        .iter()
        .map(|(p, t)| (p.clone(), t.source().to_owned()))
        .collect();
    let mut second_count = 0usize;
    let remaining_selected: Vec<PathBuf> = selected
        .iter()
        .filter(|p| fs::canonicalize(root.join(p)).is_ok_and(|abs| sources.contains_key(&abs)))
        .cloned()
        .collect();
    let remaining_abs: BTreeSet<PathBuf> = remaining_selected
        .iter()
        .filter_map(|p| fs::canonicalize(root.join(p)).ok())
        .collect();
    let mut second_rules: Vec<String> = Vec::new();
    let _ = run_workspace_passes(
        workspace,
        root,
        &remaining_selected,
        &remaining_abs,
        Applicability::Unsafe,
        crate::untangle::WorkspaceScope::FullProject,
        &mut sources,
        &mut |rule| {
            second_count += 1;
            second_rules.push(rule.to_owned());
        },
    )?;
    if second_count > 0 {
        for (path, before) in &after_first {
            let changed = sources
                .get(path)
                .is_none_or(|after| after.source() != before);
            if changed {
                let shown = path.strip_prefix(root).unwrap_or(path).to_path_buf();
                report.idempotence_failures.push((
                    shown,
                    format!(
                        "second workspace pass applied {second_count} fixes ({})",
                        second_rules.join(", ")
                    ),
                ));
                break;
            }
        }
    }
    Ok(report)
}

fn find_initial_python_workspace_files(
    resolved: &[(&PathBuf, PathBuf)],
    sources: &Sources,
    cache: &crate::scan::ScanCache<'_>,
    settings: &crate::settings::Settings,
) -> BTreeSet<PathBuf> {
    use rayon::prelude::*;

    resolved
        .par_iter()
        .filter_map(|(path, disk)| {
            let tree = sources.get(disk)?;
            let found = cache.report(
                File {
                    path,
                    disk: Some(disk),
                },
                tree.source(),
                settings,
            );
            let has_py = found.found.iter().any(|f| f.id().package() == "python");
            has_py.then(|| disk.clone())
        })
        .collect()
}

fn run_python_workspace_passes(
    workspace: &Workspace,
    root: &Path,
    selected: &[PathBuf],
    sources: &mut Sources,
    record: &mut impl FnMut(&str),
) -> Result<()> {
    let py_catalog = workspace.catalog.with_rules_filter(
        crate::fix_spec::PYTHON_WORKSPACE_FIX_RULES
            .into_iter()
            .map(|name| format!("python/{name}"))
            .collect(),
    );
    let cache = crate::scan::ScanCache::new(&py_catalog).in_project(root);
    let resolved: Vec<(&PathBuf, PathBuf)> = selected
        .iter()
        .filter_map(|path| {
            let disk = fs::canonicalize(workspace.root.join(path))
                .or_else(|_| fs::canonicalize(root.join(path)))
                .ok()?;
            Some((path, disk))
        })
        .collect();
    let mut active_files =
        find_initial_python_workspace_files(&resolved, sources, &cache, &workspace.settings);
    if active_files.is_empty() {
        return Ok(());
    }
    let mut index = WorkspaceIndex::build(sources);
    for _ in 0..10 {
        let mut progressed = false;
        let mut next_active: BTreeSet<PathBuf> = BTreeSet::new();
        for &(path, ref disk) in &resolved {
            if !active_files.contains(disk) {
                continue;
            }
            while let Some(tree) = sources.get(disk) {
                let found = cache.report(
                    File {
                        path,
                        disk: Some(disk),
                    },
                    tree.source(),
                    &workspace.settings,
                );
                let Some((rule_id, edits)) = found
                    .found
                    .iter()
                    .filter(|f| f.id().package() == "python")
                    .find_map(|f| {
                        let matched = tree.root().dfs().find(|n| {
                            n.range() == f.range
                                && matches!(
                                    n.kind().as_ref(),
                                    "aliased_import"
                                        | "assignment"
                                        | "type_alias_statement"
                                        | "function_definition"
                                        | "class_definition"
                                        | "import_from_statement"
                                )
                        })?;
                        plan_with_index(sources, Some(&index), disk, tree, f.id().name(), &matched)
                            .filter(|edits| {
                                let mutations =
                                    edits.iter().map(|(path, edits)| (path, Some(edits)));
                                may_rewrite(sources, &f.id().to_string(), mutations)
                            })
                            .map(|e| (f.id().to_string(), e))
                    })
                else {
                    break;
                };
                let mut touched = Vec::with_capacity(edits.len());
                for (file, changes) in edits {
                    let before = sources.get_mut(&file).context("missing workspace source")?;
                    *before = syntax::parse(&apply_byte_edits(before.source(), changes));
                    touched.push(file);
                }
                for file in touched {
                    index.reindex_file(&file, sources);
                    next_active.insert(file);
                }
                record(&rule_id);
                progressed = true;
            }
        }
        if !progressed {
            break;
        }
        active_files = next_active;
    }
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "workspace fix pass coordinates roots, selection, applicability, scope and mutable sources"
)]
fn run_workspace_passes(
    workspace: &Workspace,
    root: &Path,
    selected: &[PathBuf],
    selected_abs: &BTreeSet<PathBuf>,
    allowed: Applicability,
    scope: crate::untangle::WorkspaceScope,
    sources: &mut Sources,
    record: &mut impl FnMut(&str),
) -> Result<BTreeSet<PathBuf>> {
    if allowed >= Applicability::Unsafe {
        run_python_workspace_passes(workspace, root, selected, sources, record)?;
    }
    let deleted = apply_untangle_workspace(
        workspace,
        root,
        selected_abs,
        allowed,
        scope,
        sources,
        record,
    );
    Ok(deleted)
}

/// Whether the fix of `rule` may make `mutations`, where no edits stand for a deleted file.
fn may_rewrite<'a>(
    sources: &Sources,
    rule: &str,
    mutations: impl Iterator<Item = (&'a PathBuf, Option<&'a Vec<ByteEdit>>)>,
) -> bool {
    let mutations = mutations.map(|(path, edits)| match edits {
        Some(edits) => {
            let source = sources.get(path)?.source();
            Some(FileMutation::Edit(path, source, edits))
        }
        None => Some(FileMutation::Delete(path)),
    });
    let Some(mutations) = mutations.collect::<Option<Vec<_>>>() else {
        return false;
    };
    checked_mutations(&mutations, workspace_consent(rule)).is_ok()
}

fn is_allowed(sources: &Sources, planned: &PlannedUntangle) -> bool {
    let mutations = planned.mutations.iter().map(|mutation| match mutation {
        UntangleMutation::Edit { path, edits }
        | UntangleMutation::ValidatedEdit { path, edits, .. } => (path, Some(edits)),
        UntangleMutation::DeleteFile { path } => (path, None),
    });
    may_rewrite(sources, &planned.rule, mutations)
}

fn apply_untangle_workspace(
    workspace: &Workspace,
    root: &Path,
    selected_abs: &BTreeSet<PathBuf>,
    allowed: Applicability,
    scope: crate::untangle::WorkspaceScope,
    sources: &mut Sources,
    record: &mut impl FnMut(&str),
) -> BTreeSet<PathBuf> {
    let mut deleted: BTreeSet<PathBuf> = BTreeSet::new();
    let Ok(session) = crate::workspace_rules::InMemoryWorkspaceSession::new(root) else {
        return deleted;
    };
    for _ in 0..32 {
        let ws_files: Vec<PathBuf> = sources
            .keys()
            .filter(|p| {
                scope == crate::untangle::WorkspaceScope::FullProject || selected_abs.contains(*p)
            })
            .map(|p| p.strip_prefix(root).unwrap_or(p).to_path_buf())
            .collect();
        let ws_sources: Vec<Option<String>> = sources
            .iter()
            .filter(|(p, _)| {
                scope == crate::untangle::WorkspaceScope::FullProject || selected_abs.contains(*p)
            })
            .map(|(_, t)| Some(t.source().to_owned()))
            .collect();
        let Ok(pass) = session.run(
            &workspace.catalog,
            &ws_files,
            &ws_sources,
            scope,
            &workspace.settings.untangle,
        ) else {
            break;
        };
        let planned = plan_untangle_mutations(root, sources, selected_abs, &pass.issues, allowed);
        if planned.is_empty() {
            break;
        }
        let mut progressed = false;
        for item in planned {
            if !is_allowed(sources, &item) {
                continue;
            }
            let mut staged_edits: Vec<(PathBuf, syntax::Root)> = Vec::new();
            let mut staged_deletes: Vec<PathBuf> = Vec::new();
            let mut all_valid = true;
            for mutation in item.mutations {
                match mutation {
                    UntangleMutation::Edit { path, edits } => {
                        let Some(before) = sources.get(&path) else {
                            all_valid = false;
                            break;
                        };
                        let next = apply_byte_edits(before.source(), edits);
                        if next == before.source()
                            || !crate::scan::accepts_rewrite(&path, before.source(), &next)
                        {
                            all_valid = false;
                            break;
                        }
                        staged_edits.push((path, syntax::parse(&next)));
                    }
                    UntangleMutation::ValidatedEdit { path, parsed, .. } => {
                        if !sources.contains_key(&path) {
                            all_valid = false;
                            break;
                        }
                        staged_edits.push((path, parsed));
                    }
                    UntangleMutation::DeleteFile { path } => {
                        if !sources.contains_key(&path) {
                            all_valid = false;
                            break;
                        }
                        staged_deletes.push(path);
                    }
                }
            }
            if !all_valid || (staged_edits.is_empty() && staged_deletes.is_empty()) {
                continue;
            }
            for (path, parsed) in staged_edits {
                sources.insert(path, parsed);
            }
            for path in staged_deletes {
                sources.remove(&path);
                deleted.insert(path);
            }
            record(&item.rule);
            progressed = true;
        }
        if !progressed {
            break;
        }
    }
    deleted
}

fn write_workspace_changes(
    root: &Path,
    original: &BTreeMap<PathBuf, String>,
    sources: &Sources,
    deleted: &BTreeSet<PathBuf>,
) -> Result<()> {
    let mut changes: Vec<_> = sources
        .iter()
        .filter_map(|(path, after)| {
            let after = after.source();
            let before = original.get(path)?;
            (before != after).then_some(FileEdit {
                path,
                before: Some(before),
                after: Some(after),
            })
        })
        .collect();
    for path in deleted {
        if let Some(before) = original.get(path) {
            changes.push(FileEdit {
                path,
                before: Some(before),
                after: None,
            });
        }
    }
    if !changes.is_empty() {
        write_python_files(root, &changes)?;
    }
    Ok(())
}
