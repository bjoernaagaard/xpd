//! Format-preserving mechanical Python refactors validated with `libcst`:
//! `xpd untangle --move <from> <to>` and `xpd untangle --inline-facade <facade>`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};

use serde::Serialize;
use similar::TextDiff;

use crate::imports;
use crate::output::Format;
use crate::rewrite::files::{
    ByteEdit, FileEdit, apply_byte_edits, collect_python_files, validate_python_syntax,
    write_python_files,
};
use crate::rewrite::move_module::{
    SyntaxCheck, apply_move_plan, plan_move_module, resolve_from_target,
};
use crate::syntax;

/// Whether a mechanical refactor writes changes to disk or only prints a preview diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RefactorMode {
    DryRun,
    Apply,
}

#[derive(Debug, Serialize)]
struct FileChange {
    path: String,
    rewrites: usize,
    diff: String,
}

#[derive(Debug, Serialize)]
struct RefactorReport {
    action: String,
    applied: bool,
    moved: Option<(String, String)>,
    removed: Option<String>,
    files_changed: usize,
    total_rewrites: usize,
    changes: Vec<FileChange>,
}

/// Moves a Python module from `from` to `to` and rewrites every absolute and relative import
/// referencing it across `project_root`, preserving formatting and validating every edited
/// file with `libcst`.
pub(super) fn move_module(
    project_root: &Path,
    from: &Path,
    to: &Path,
    mode: RefactorMode,
    format: Format,
) -> Result<()> {
    let check = match mode {
        RefactorMode::DryRun => SyntaxCheck::Validate,
        RefactorMode::Apply => SyntaxCheck::Defer,
    };
    let mut plan = plan_move_module(project_root, from, to, check)?;
    if mode == RefactorMode::Apply {
        apply_move_plan(&mut plan)?;
    }
    let planned: BTreeMap<PathBuf, (String, String, usize)> = plan
        .updates
        .into_iter()
        .map(|(path, u)| (path, (u.original, u.updated, u.rewrites)))
        .collect();
    let (changes, total_rewrites) = collect_file_changes(&plan.root, &planned);
    let report = RefactorReport {
        action: "move".to_owned(),
        applied: mode == RefactorMode::Apply,
        moved: Some((
            display_rel(&plan.root, &plan.from_abs),
            display_rel(&plan.root, &plan.to_abs),
        )),
        removed: None,
        files_changed: changes.len(),
        total_rewrites,
        changes,
    };
    print_report(&report, format)
}

/// Rewrites every caller importing names from a pure re-export facade module `facade` so they
/// import directly from the defining target modules, validates every edited file with `libcst`,
/// and removes `facade` when `--apply` is set.
pub(super) fn inline_facade(
    project_root: &Path,
    facade: &Path,
    mode: RefactorMode,
    format: Format,
) -> Result<()> {
    let root = fs::canonicalize(project_root).or_else(|_| std::path::absolute(project_root))?;
    let facade_abs = fs::canonicalize(facade)
        .with_context(|| format!("facade module {} does not exist", facade.display()))?;
    ensure!(
        facade_abs.extension().and_then(|ext| ext.to_str()) == Some("py"),
        "facade {} must be a .py module",
        facade.display()
    );
    let facade_text = fs::read_to_string(&facade_abs)
        .with_context(|| format!("cannot read {}", facade_abs.display()))?;
    let facade_mod = imports::module_name(&facade_abs, Path::is_file).with_context(|| {
        format!(
            "cannot infer Python module name for {}",
            facade_abs.display()
        )
    })?;
    let reexports = extract_facade_reexports(&facade_abs, &facade_mod, &facade_text)?;
    ensure!(
        !reexports.is_empty(),
        "{} has no re-exported `from ... import ...` symbols to inline",
        facade.display()
    );

    let py_files = collect_python_files(&root)?;
    let mut planned: BTreeMap<PathBuf, (String, String, usize)> = BTreeMap::new();
    for file in &py_files {
        if *file == facade_abs {
            continue;
        }
        let original =
            fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()))?;
        let (updated, count) =
            rewrite_callers_for_facade(file, &facade_abs, &facade_mod, &reexports, &original)?;
        if count > 0 && updated != original {
            if mode == RefactorMode::DryRun {
                validate_python_syntax(file, &updated)?;
            }
            planned.insert(file.clone(), (original, updated, count));
        }
    }

    if mode == RefactorMode::Apply {
        let mut edits = file_edits(&planned);
        edits.push(FileEdit {
            path: &facade_abs,
            before: Some(&facade_text),
            after: None,
        });
        write_python_files(&root, &edits)?;
    }

    let (changes, total_rewrites) = collect_file_changes(&root, &planned);
    let report = RefactorReport {
        action: "inline-facade".to_owned(),
        applied: mode == RefactorMode::Apply,
        moved: None,
        removed: Some(display_rel(&root, &facade_abs)),
        files_changed: changes.len(),
        total_rewrites,
        changes,
    };
    print_report(&report, format)
}

fn file_edits(planned: &BTreeMap<PathBuf, (String, String, usize)>) -> Vec<FileEdit<'_>> {
    planned
        .iter()
        .map(|(path, (before, after, _))| FileEdit {
            path,
            before: Some(before),
            after: Some(after),
        })
        .collect()
}

fn collect_file_changes(
    root: &Path,
    planned: &BTreeMap<PathBuf, (String, String, usize)>,
) -> (Vec<FileChange>, usize) {
    let mut changes = Vec::new();
    let mut total_rewrites = 0;
    for (path, (original, updated, count)) in planned {
        let shown = display_rel(root, path);
        let diff = unified_diff(&shown, original, updated);
        total_rewrites += *count;
        changes.push(FileChange {
            path: shown,
            rewrites: *count,
            diff,
        });
    }
    (changes, total_rewrites)
}

/// Maps each name exported by a facade module to `(target_module, original_symbol_name)`.
fn extract_facade_reexports(
    facade_abs: &Path,
    facade_mod: &str,
    source: &str,
) -> Result<BTreeMap<String, (String, String)>> {
    let tree = syntax::parse(source);
    let mut map = BTreeMap::new();
    for stmt in tree.root().children() {
        match stmt.kind().as_ref() {
            "import_from_statement" => {
                let Some(module_node) = stmt.field("module_name") else {
                    continue;
                };
                let Some(target_mod) = resolve_from_target(
                    facade_abs,
                    Some(facade_mod),
                    &module_node,
                    facade_abs.parent().unwrap_or(Path::new("")),
                ) else {
                    continue;
                };
                for name_node in stmt.field_children("name") {
                    if name_node.kind() == "aliased_import" {
                        if let (Some(orig), Some(alias)) =
                            (name_node.field("name"), name_node.field("alias"))
                        {
                            map.insert(
                                alias.text().into_owned(),
                                (target_mod.clone(), orig.text().into_owned()),
                            );
                        }
                    } else if name_node.kind() == "dotted_name" {
                        let name = name_node.text().into_owned();
                        map.insert(name.clone(), (target_mod.clone(), name));
                    }
                }
            }
            "expression_statement" | "comment" | "future_import_statement" => {
                if stmt.kind() == "expression_statement" {
                    let Some(inner) = stmt.named_children().next() else {
                        bail!(
                            "non-facade module: {} defines logic beyond re-exports and __all__; refusing to inline",
                            facade_abs.display()
                        );
                    };
                    if inner.kind() == "string"
                        || (inner.kind() == "assignment"
                            && inner
                                .field("left")
                                .is_some_and(|lhs| lhs.text() == "__all__"))
                    {
                        continue;
                    }
                    if let Some((alias, target)) =
                        super::python_facts::pure_alias_assignment(&inner)
                    {
                        let Some(resolved) = map.get(&target).cloned() else {
                            bail!(
                                "unresolved facade alias in {}: alias `{alias} = {target}` does not reference an imported symbol; refusing to inline",
                                facade_abs.display()
                            );
                        };
                        map.insert(alias, resolved);
                        continue;
                    }
                    bail!(
                        "non-facade module: {} defines logic beyond re-exports and __all__; refusing to inline",
                        facade_abs.display()
                    );
                }
            }
            "function_definition" | "class_definition" | "decorated_definition" => {
                bail!(
                    "non-facade module: {} defines functions or classes; it is not a pure facade module",
                    facade_abs.display()
                );
            }
            "pass_statement" => {}
            other => {
                bail!(
                    "non-facade module: {} contains `{other}` beyond re-exports and __all__; refusing to inline",
                    facade_abs.display()
                );
            }
        }
    }
    Ok(map)
}

fn rewrite_callers_for_facade(
    file: &Path,
    facade_abs: &Path,
    facade_mod: &str,
    reexports: &BTreeMap<String, (String, String)>,
    source: &str,
) -> Result<(String, usize)> {
    let tree = syntax::parse(source);
    let file_mod = imports::module_name(file, Path::is_file);
    let mut edits = Vec::new();

    for node in tree.root().dfs() {
        if node.kind() == "import_statement" {
            for name_node in node.field_children("name") {
                let target = if name_node.kind() == "aliased_import" {
                    name_node
                        .field("name")
                        .map(|n| n.text().into_owned())
                        .unwrap_or_default()
                } else {
                    name_node.text().into_owned()
                };
                if target == facade_mod {
                    bail!(
                        "cannot inline bare import in {}: bare `import {facade_mod}` cannot be safely inlined automatically",
                        file.display()
                    );
                }
            }
            continue;
        }
        if node.kind() != "import_from_statement" {
            continue;
        }
        let Some(module_node) = node.field("module_name") else {
            continue;
        };
        let resolved = resolve_from_target(
            file,
            file_mod.as_deref(),
            &module_node,
            facade_abs.parent().unwrap_or(Path::new("")),
        );
        if resolved.as_deref() != Some(facade_mod) {
            continue;
        }
        let range = node.range();
        let line_start = source[..range.start].rfind('\n').map_or(0, |pos| pos + 1);
        let indent = &source[line_start..range.start];
        let mut grouped: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for name_node in node.field_children("name") {
            let (imported, bound) = if name_node.kind() == "aliased_import" {
                let Some(orig) = name_node.field("name") else {
                    continue;
                };
                let Some(alias) = name_node.field("alias") else {
                    continue;
                };
                (orig.text().into_owned(), alias.text().into_owned())
            } else {
                let name = name_node.text().into_owned();
                (name.clone(), name)
            };
            let Some((target_mod, orig_name)) = reexports.get(&imported) else {
                bail!(
                    "missing facade re-export in {}: `{imported}` is not a re-exported name of {facade_mod}",
                    file.display()
                );
            };
            let spec = if *orig_name == bound {
                orig_name.clone()
            } else {
                format!("{orig_name} as {bound}")
            };
            grouped.entry(target_mod.as_str()).or_default().push(spec);
        }
        if grouped.is_empty() {
            continue;
        }
        let mut lines = Vec::with_capacity(grouped.len());
        for (idx, (target_mod, items)) in grouped.into_iter().enumerate() {
            let prefix = if idx == 0 { "" } else { indent };
            lines.push(format!(
                "{prefix}from {target_mod} import {}",
                items.join(", ")
            ));
        }
        edits.push(ByteEdit {
            start: range.start,
            end: range.end,
            replacement: lines.join("\n"),
        });
    }

    let count = edits.len();
    Ok((apply_byte_edits(source, edits), count))
}

fn display_rel(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn unified_diff(label: &str, original: &str, updated: &str) -> String {
    TextDiff::from_lines(original, updated)
        .unified_diff()
        .header(&format!("a/{label}"), &format!("b/{label}"))
        .to_string()
}

fn print_report(report: &RefactorReport, format: Format) -> Result<()> {
    match format {
        Format::Json => println!("{}", serde_json::to_string_pretty(report)?),
        Format::Text => {
            let verb = if report.applied { "Applied" } else { "Preview" };
            match (&report.moved, &report.removed) {
                (Some((from, to)), _) => {
                    println!(
                        "{verb} move `{from}` -> `{to}` ({} files, {} import rewrites)",
                        report.files_changed, report.total_rewrites
                    );
                }
                (_, Some(removed)) => {
                    println!(
                        "{verb} inline-facade `{removed}` ({} files, {} import rewrites)",
                        report.files_changed, report.total_rewrites
                    );
                }
                _ => {}
            }
            for change in &report.changes {
                print!("{}", change.diff);
            }
            if !report.applied {
                println!("Pass `--apply` to write these changes to disk.");
            }
        }
    }
    Ok(())
}
