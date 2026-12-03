//! Pure workspace module-move planner shared by `xpd untangle --move` and `vague-module-name` plans.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

use super::files::{
    ByteEdit, FileEdit, apply_byte_edits, collect_python_files, validate_python_syntax,
    write_python_files,
};
use crate::imports;
use crate::syntax::{self, Node};

/// Planned text update for one Python file during a module move.
#[derive(Debug, Clone)]
pub(crate) struct PlannedFileUpdate {
    pub(crate) original: String,
    pub(crate) updated: String,
    pub(crate) rewrites: usize,
}

/// Complete, validated plan for moving a Python module and updating every importer in a workspace.
#[derive(Debug)]
pub(crate) struct MovePlan {
    pub(crate) root: PathBuf,
    pub(crate) from_abs: PathBuf,
    pub(crate) to_abs: PathBuf,
    pub(crate) updates: BTreeMap<PathBuf, PlannedFileUpdate>,
}

/// Whether planning validates rewritten Python files with `libcst` immediately.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SyntaxCheck {
    Validate,
    Defer,
}

/// Computes all workspace import edits required to move `from` to `to` without touching disk.
pub(crate) fn plan_move_module(
    project_root: &Path,
    from: &Path,
    to: &Path,
    check: SyntaxCheck,
) -> Result<MovePlan> {
    let root = fs::canonicalize(project_root).or_else(|_| std::path::absolute(project_root))?;
    let from_abs = fs::canonicalize(from)
        .with_context(|| format!("source module {} does not exist", from.display()))?;
    ensure!(
        from_abs.extension().and_then(|ext| ext.to_str()) == Some("py"),
        "source {} must be a .py module",
        from.display()
    );
    let to_abs = if to.is_absolute() {
        to.to_path_buf()
    } else {
        std::path::absolute(to)?
    };
    ensure!(
        to_abs.extension().and_then(|ext| ext.to_str()) == Some("py"),
        "destination {} must be a .py module",
        to.display()
    );
    ensure!(
        !to_abs.exists(),
        "destination {} already exists",
        to_abs.display()
    );

    let old_mod = imports::module_name(&from_abs, Path::is_file)
        .with_context(|| format!("cannot infer Python module name for {}", from_abs.display()))?;
    let new_mod = infer_destination_module(&root, &from_abs, &to_abs)?;

    let py_files = collect_python_files(&root)?;
    let mut updates = BTreeMap::new();
    for file in &py_files {
        let original =
            fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()))?;
        let (rewritten, rewrites) =
            rewrite_imports_for_move(file, &from_abs, &old_mod, &new_mod, &original);
        if rewrites > 0 && rewritten != original {
            if check == SyntaxCheck::Validate {
                validate_python_syntax(file, &rewritten)?;
            }
            updates.insert(
                file.clone(),
                PlannedFileUpdate {
                    original,
                    updated: rewritten,
                    rewrites,
                },
            );
        }
    }
    Ok(MovePlan {
        root,
        from_abs,
        to_abs,
        updates,
    })
}

/// Applies a [`MovePlan`] atomically through the rollback journal and returns the remaining caller updates.
pub(crate) fn apply_move_plan(plan: &mut MovePlan) -> Result<()> {
    if let Some(parent) = plan.to_abs.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("cannot create directory {}", parent.display()))?;
    }
    let original = fs::read_to_string(&plan.from_abs)?;
    let moved = plan.updates.remove(&plan.from_abs);
    let mut edits: Vec<FileEdit<'_>> = plan
        .updates
        .iter()
        .map(|(path, update)| FileEdit {
            path,
            before: Some(update.original.as_str()),
            after: Some(update.updated.as_str()),
        })
        .collect();
    edits.push(FileEdit {
        path: &plan.to_abs,
        before: None,
        after: Some(
            moved
                .as_ref()
                .map_or(original.as_str(), |u| u.updated.as_str()),
        ),
    });
    edits.push(FileEdit {
        path: &plan.from_abs,
        before: Some(
            moved
                .as_ref()
                .map_or(original.as_str(), |u| u.original.as_str()),
        ),
        after: None,
    });
    write_python_files(&plan.root, &edits)
}

/// Lists all workspace files that import `module_abs`.
pub(crate) fn importers_of(project_root: &Path, module_abs: &Path) -> Result<Vec<PathBuf>> {
    let root = fs::canonicalize(project_root).or_else(|_| std::path::absolute(project_root))?;
    let Some(old_mod) = imports::module_name(module_abs, Path::is_file) else {
        return Ok(Vec::new());
    };
    let py_files = collect_python_files(&root)?;
    let mut importers = Vec::new();
    for file in py_files {
        if file == module_abs {
            continue;
        }
        let Ok(source) = fs::read_to_string(&file) else {
            continue;
        };
        let (_, count) = rewrite_imports_for_move(&file, module_abs, &old_mod, &old_mod, &source);
        if count > 0 {
            importers.push(file);
        }
    }
    Ok(importers)
}

fn infer_destination_module(root: &Path, from_abs: &Path, to_abs: &Path) -> Result<String> {
    let from_dir = from_abs.parent().unwrap_or(root);
    let mut package_top = from_dir;
    while package_top.join("__init__.py").is_file() {
        let Some(parent) = package_top.parent() else {
            break;
        };
        package_top = parent;
    }
    let relative = to_abs
        .strip_prefix(package_top)
        .or_else(|_| to_abs.strip_prefix(root))
        .with_context(|| {
            format!(
                "destination {} must lie under package root {}",
                to_abs.display(),
                package_top.display()
            )
        })?;
    let mut parts: Vec<String> = relative
        .components()
        .filter_map(|part| part.as_os_str().to_str().map(str::to_owned))
        .collect();
    let last = parts.pop().context("destination path has no file name")?;
    if last != "__init__.py" {
        let stem = Path::new(&last)
            .file_stem()
            .and_then(|s| s.to_str())
            .context("destination file has invalid stem")?;
        parts.push(stem.to_owned());
    }
    ensure!(
        !parts.is_empty(),
        "cannot derive module name from {}",
        to_abs.display()
    );
    Ok(parts.join("."))
}

fn rewrite_imports_for_move(
    file: &Path,
    from_abs: &Path,
    old_mod: &str,
    new_mod: &str,
    source: &str,
) -> (String, usize) {
    let tree = syntax::parse(source);
    let mut edits = Vec::new();
    let file_mod = imports::module_name(file, Path::is_file);
    let (old_parent, old_leaf) = old_mod
        .rsplit_once('.')
        .map_or(("", old_mod), |(parent, leaf)| (parent, leaf));
    let (new_parent, new_leaf) = new_mod
        .rsplit_once('.')
        .map_or(("", new_mod), |(parent, leaf)| (parent, leaf));

    let moved_dir_changed = old_parent != new_parent;
    let is_moved_file = file == from_abs;

    for node in tree.root().dfs() {
        match node.kind().as_ref() {
            "import_from_statement" => {
                let Some(module_node) = node.field("module_name") else {
                    continue;
                };
                let resolved = resolve_from_target(
                    file,
                    file_mod.as_deref(),
                    &module_node,
                    from_abs.parent().unwrap_or(Path::new("")),
                );
                if resolved.as_deref() == Some(old_mod) {
                    let range = module_node.range();
                    edits.push(ByteEdit {
                        start: range.start,
                        end: range.end,
                        replacement: new_mod.to_owned(),
                    });
                } else if !old_parent.is_empty() && resolved.as_deref() == Some(old_parent) {
                    let rel_mode = if is_moved_file && moved_dir_changed {
                        MovedRelativeMode::MakeAbsolute
                    } else {
                        MovedRelativeMode::KeepOriginal
                    };
                    rewrite_parent_from_import(
                        &node,
                        source,
                        &module_node,
                        (old_leaf, new_parent, new_leaf),
                        rel_mode,
                        &mut edits,
                    );
                } else if is_moved_file
                    && moved_dir_changed
                    && module_node.kind() == "relative_import"
                    && let Some(abs_target) = resolved
                {
                    let range = module_node.range();
                    edits.push(ByteEdit {
                        start: range.start,
                        end: range.end,
                        replacement: abs_target,
                    });
                }
            }
            "import_statement" => {
                for name_node in node.field_children("name") {
                    if name_node.kind() == "dotted_name" && name_node.text() == old_mod {
                        let range = name_node.range();
                        edits.push(ByteEdit {
                            start: range.start,
                            end: range.end,
                            replacement: new_mod.to_owned(),
                        });
                    } else if name_node.kind() == "aliased_import"
                        && let Some(target) = name_node.field("name")
                        && target.text() == old_mod
                    {
                        let range = target.range();
                        edits.push(ByteEdit {
                            start: range.start,
                            end: range.end,
                            replacement: new_mod.to_owned(),
                        });
                    }
                }
            }
            _ => {}
        }
    }

    let count = edits.len();
    (apply_byte_edits(source, edits), count)
}

#[derive(Clone, Copy)]
enum MovedRelativeMode {
    KeepOriginal,
    MakeAbsolute,
}

fn rewrite_parent_from_import(
    node: &Node<'_>,
    source: &str,
    module_node: &Node<'_>,
    moved: (&str, &str, &str),
    mode: MovedRelativeMode,
    edits: &mut Vec<ByteEdit>,
) {
    let (old_leaf, new_parent, new_leaf) = moved;
    let mut kept = Vec::new();
    let mut moved_line: Option<String> = None;
    for name_node in node.field_children("name") {
        let raw = name_node.text();
        let trimmed = raw.trim();
        let imported_name = trimmed.split(" as ").next().unwrap_or("").trim();
        if imported_name == old_leaf {
            let line = if new_parent.is_empty() {
                if let Some((_, alias)) = trimmed.split_once(" as ") {
                    format!("import {new_leaf} as {}", alias.trim())
                } else if new_leaf == old_leaf {
                    format!("import {new_leaf}")
                } else {
                    format!("import {new_leaf} as {old_leaf}")
                }
            } else if let Some((_, alias)) = trimmed.split_once(" as ") {
                format!("from {new_parent} import {new_leaf} as {}", alias.trim())
            } else if new_leaf == old_leaf {
                format!("from {new_parent} import {new_leaf}")
            } else {
                format!("from {new_parent} import {new_leaf} as {old_leaf}")
            };
            moved_line = Some(line);
        } else {
            kept.push(trimmed.to_owned());
        }
    }
    let Some(moved_stmt) = moved_line else {
        if matches!(mode, MovedRelativeMode::MakeAbsolute)
            && module_node.kind() == "relative_import"
        {
            let range = module_node.range();
            let resolved_parent = moved.1;
            if !resolved_parent.is_empty() {
                edits.push(ByteEdit {
                    start: range.start,
                    end: range.end,
                    replacement: resolved_parent.to_owned(),
                });
            }
        }
        return;
    };
    let stmt_range = node.range();
    let replacement = if kept.is_empty() {
        moved_stmt
    } else {
        let line_start = source[..stmt_range.start]
            .rfind('\n')
            .map_or(0, |pos| pos + 1);
        let indent = &source[line_start..stmt_range.start];
        format!(
            "from {} import {}\n{indent}{moved_stmt}",
            module_node.text(),
            kept.join(", ")
        )
    };
    edits.push(ByteEdit {
        start: stmt_range.start,
        end: stmt_range.end,
        replacement,
    });
}

pub(crate) fn resolve_from_target(
    file: &Path,
    file_mod: Option<&str>,
    module_node: &Node<'_>,
    _fallback_dir: &Path,
) -> Option<String> {
    if let Some(statement) = module_node.parent()
        && let Some(target) = imports::resolve_from_module(file, &statement, &Path::is_file)
        && let Some(name) = imports::module_name(&target, Path::is_file)
        && module_node.kind() == "relative_import"
    {
        return Some(name);
    }
    if module_node.kind() != "relative_import" {
        return Some(module_node.text().into_owned());
    }
    let current = file_mod?;
    let is_init = file.file_name().and_then(|s| s.to_str()) == Some("__init__.py");
    let mut base_parts: Vec<&str> = current.split('.').collect();
    if !is_init {
        base_parts.pop();
    }
    let dots = module_node.child(0).map_or(1, |prefix| prefix.text().len());
    for _ in 1..dots {
        if base_parts.is_empty() {
            return None;
        }
        base_parts.pop();
    }
    let named = module_node
        .children()
        .find(|child| child.kind() == "dotted_name")
        .map(|node| node.text().into_owned());
    if let Some(tail) = named {
        if base_parts.is_empty() {
            Some(tail)
        } else {
            Some(format!("{}.{tail}", base_parts.join(".")))
        }
    } else if base_parts.is_empty() {
        None
    } else {
        Some(base_parts.join("."))
    }
}
