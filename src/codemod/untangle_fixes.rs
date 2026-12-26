//! Workspace-level codemods for `untangle/*` findings (`default-argument`, `unreferenced`,
//! `import-cycle`, `orphaned-module`, `single-use-module`, `single-use-wrapper`,
//! `bypassed-package-facade`, `inline-project-helper`, `inline-exported-expression`).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use rayon::prelude::*;

use super::files::{ByteEdit, apply_byte_edits};
use crate::fix_safety::Applicability;
use crate::report::Issue;
use crate::rewrite::call_edit::CallEditSpec;
use crate::rewrite::call_edit::apply_call_edit;
use crate::syntax::{Node, Root};

use super::python_workspace::{binds, identifiers, label, reflective, stable_target};

/// One file-level workspace mutation produced by an `untangle/*` codemod.
pub(crate) enum UntangleMutation {
    Edit {
        path: PathBuf,
        edits: Vec<ByteEdit>,
    },
    ValidatedEdit {
        path: PathBuf,
        edits: Vec<ByteEdit>,
        parsed: Root,
    },
    DeleteFile {
        path: PathBuf,
    },
}

/// One planned `untangle/*` fix with its rule ID and resulting file mutations.
pub(crate) struct PlannedUntangle {
    pub(crate) rule: String,
    pub(crate) mutations: Vec<UntangleMutation>,
}

fn edits_change_source(src: &str, edits: &[ByteEdit]) -> bool {
    edits
        .iter()
        .any(|edit| src.get(edit.start..edit.end) != Some(edit.replacement.as_str()))
}

fn edits_accepted(src: &str, edits: Vec<ByteEdit>) -> bool {
    let next = apply_byte_edits(src, edits);
    next != src && crate::syntax::accepts_python_rewrite(src, &next)
}

#[derive(Clone, Copy)]
struct BeforeSyntax {
    parses: bool,
    repeats: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ImportRepeatCheck {
    Skip,
    Verify,
}

fn edits_accepted_with_before(
    src: &str,
    before: BeforeSyntax,
    edits: Vec<ByteEdit>,
    check_imports: ImportRepeatCheck,
) -> bool {
    if !before.parses {
        return false;
    }
    let next = apply_byte_edits(src, edits);
    if next == src || !crate::syntax::parses_python_cells(&next) {
        return false;
    }
    check_imports == ImportRepeatCheck::Skip
        || crate::syntax::repeated_imports(&crate::syntax::parse(&next)) <= before.repeats
}

fn line_starts(src: &str) -> Vec<usize> {
    let mut starts = vec![0usize];
    for (idx, byte) in src.bytes().enumerate() {
        if byte == b'\n' {
            starts.push(idx + 1);
        }
    }
    starts
}

fn line_range_from_starts(starts: &[usize], src_len: usize, line: usize) -> Option<Range<usize>> {
    let idx = line.checked_sub(1)?;
    let &start = starts.get(idx)?;
    if start >= src_len {
        return None;
    }
    let end = starts.get(idx + 1).copied().unwrap_or(src_len);
    Some(start..end)
}

/// One Stage B feasibility check dispatched in batch by [`evaluate_feasibility_batch`].
pub(crate) struct FeasibilityCheck<'a> {
    pub(crate) rule_name: &'a str,
    pub(crate) diagnostic: &'a crate::untangle::WorkspaceDiagnostic,
    pub(crate) primary_idx: usize,
}

fn edits_overlap(a: &[ByteEdit], b: &[ByteEdit]) -> bool {
    a.iter().any(|ea| {
        b.iter().any(|eb| {
            if ea.start == ea.end && eb.start == eb.end {
                ea.start == eb.start
            } else {
                ea.start < eb.end && eb.start < ea.end
            }
        })
    })
}

fn validate_edit_batch(
    src: &str,
    before_repeats: Option<usize>,
    items: &[(usize, Vec<ByteEdit>)],
    out: &mut [(usize, bool)],
) {
    if items.is_empty() {
        return;
    }
    let mut combined = Vec::new();
    for (_, edits) in items {
        combined.extend(edits.iter().cloned());
    }
    let after = apply_byte_edits(src, combined);
    let ok = crate::syntax::parses_python_cells(&after)
        && before_repeats.is_none_or(|before| {
            crate::syntax::repeated_imports(&crate::syntax::parse(&after)) <= before
        });
    if ok {
        for &(slot, _) in items {
            out[slot].1 = true;
        }
        return;
    }
    if items.len() == 1 {
        return;
    }
    let mid = items.len() / 2;
    validate_edit_batch(src, before_repeats, &items[..mid], out);
    validate_edit_batch(src, before_repeats, &items[mid..], out);
}

fn validate_file_edit_group(
    src: &str,
    before_repeats: Option<usize>,
    candidates: Vec<(usize, Vec<ByteEdit>)>,
    results: &mut [(usize, bool)],
) {
    if candidates.is_empty() {
        return;
    }
    let mut layers: Vec<Vec<(usize, Vec<ByteEdit>)>> = Vec::new();
    for item in candidates {
        if let Some(layer) = layers.iter_mut().find(|layer| {
            !layer
                .iter()
                .any(|existing| edits_overlap(&existing.1, &item.1))
        }) {
            layer.push(item);
        } else {
            layers.push(vec![item]);
        }
    }
    for layer in layers {
        validate_edit_batch(src, before_repeats, &layer, results);
    }
}

fn enclosing_clean_top_stmt(tree: &Root, edits: &[ByteEdit]) -> Option<Range<usize>> {
    if tree.root().get_inner_node().has_error()
        || edits
            .iter()
            .any(|edit| edit.replacement.contains("__future__"))
    {
        return None;
    }
    let src = tree.source();
    let min_start = edits.iter().map(|e| e.start).min()?;
    let max_end = edits.iter().map(|e| e.end).max()?;
    for child in tree.root().children() {
        let r = child.range();
        if r.start <= min_start && max_end <= r.end {
            if child.kind() == "future_import_statement" {
                return None;
            }
            let starts_at_bol = r.start == 0 || src.as_bytes().get(r.start - 1) == Some(&b'\n');
            let ends_at_eol =
                r.end == src.len() || matches!(src.as_bytes().get(r.end), Some(b'\n' | b'\r'));
            return (starts_at_bol && ends_at_eol).then_some(r);
        }
        if r.start > min_start {
            break;
        }
    }
    None
}

fn validate_edit_batch_slice(
    src: &str,
    stmt_range: &Range<usize>,
    items: &[(usize, Vec<ByteEdit>)],
    out: &mut [(usize, bool)],
) {
    if items.is_empty() {
        return;
    }
    let mut shifted = Vec::new();
    for (_, edits) in items {
        for edit in edits {
            shifted.push(ByteEdit {
                start: edit.start - stmt_range.start,
                end: edit.end - stmt_range.start,
                replacement: edit.replacement.clone(),
            });
        }
    }
    let after = apply_byte_edits(&src[stmt_range.clone()], shifted);
    if crate::syntax::parses_python_cells(&after) {
        for &(slot, _) in items {
            out[slot].1 = true;
        }
        return;
    }
    if items.len() == 1 {
        return;
    }
    let mid = items.len() / 2;
    validate_edit_batch_slice(src, stmt_range, &items[..mid], out);
    validate_edit_batch_slice(src, stmt_range, &items[mid..], out);
}

type StmtEditGroup = (Range<usize>, Vec<(usize, Vec<ByteEdit>)>);

fn validate_default_edit_group(
    tree: &Root,
    candidates: Vec<(usize, Vec<ByteEdit>)>,
    results: &mut [(usize, bool)],
) {
    let src = tree.source();
    if candidates.is_empty() {
        return;
    }
    let mut by_stmt: Vec<StmtEditGroup> = Vec::new();
    let mut fallback = Vec::new();
    let mut unique_bytes = 0usize;
    for (slot, edits) in candidates {
        if let Some(stmt_range) = enclosing_clean_top_stmt(tree, &edits) {
            if let Some(existing) = by_stmt.iter_mut().find(|(r, _)| *r == stmt_range) {
                existing.1.push((slot, edits));
            } else {
                unique_bytes += stmt_range.len();
                by_stmt.push((stmt_range, vec![(slot, edits)]));
            }
        } else {
            fallback.push((slot, edits));
        }
    }
    if unique_bytes * 2 < src.len() {
        for (stmt_range, stmt_candidates) in by_stmt {
            let mut layers: Vec<Vec<(usize, Vec<ByteEdit>)>> = Vec::new();
            for item in stmt_candidates {
                if let Some(layer) = layers.iter_mut().find(|layer| {
                    !layer
                        .iter()
                        .any(|existing| edits_overlap(&existing.1, &item.1))
                }) {
                    layer.push(item);
                } else {
                    layers.push(vec![item]);
                }
            }
            for layer in layers {
                validate_edit_batch_slice(src, &stmt_range, &layer, results);
            }
        }
        validate_file_edit_group(src, None, fallback, results);
    } else {
        for (_, stmt_candidates) in by_stmt {
            fallback.extend(stmt_candidates);
        }
        validate_file_edit_group(src, None, fallback, results);
    }
}

fn evaluate_file_local_checks(
    src: &str,
    checks: &[(usize, &FeasibilityCheck<'_>)],
) -> Vec<(usize, bool)> {
    let mut results: Vec<(usize, bool)> = checks.iter().map(|&(idx, _)| (idx, false)).collect();
    let tree = crate::syntax::parse(src);
    let starts = line_starts(src);
    let mut default_candidates = Vec::new();
    let mut import_candidates = Vec::new();
    for (slot, &(_, check)) in checks.iter().enumerate() {
        let line = check
            .diagnostic
            .places
            .first()
            .and_then(|(_, line)| *line)
            .unwrap_or(1);
        let Some(span) = line_range_from_starts(&starts, src.len(), line) else {
            continue;
        };
        let Some(symbol) = check.diagnostic.symbol.as_deref() else {
            continue;
        };
        let edits = match check.rule_name {
            "default-argument" => fix_default_argument_span(&tree, &span, symbol),
            "bypassed-package-facade" => fix_facade_import_span(&tree, &span, symbol),
            _ => None,
        };
        let Some(edits) = edits else {
            continue;
        };
        if !edits_change_source(src, &edits) {
            continue;
        }
        let touches_import = check.rule_name == "bypassed-package-facade"
            || edits.iter().any(|edit| {
                edit.replacement.contains("import")
                    || src
                        .get(edit.start..edit.end)
                        .is_some_and(|slice| slice.contains("import"))
            });
        if touches_import {
            import_candidates.push((slot, edits));
        } else {
            default_candidates.push((slot, edits));
        }
    }
    if default_candidates.is_empty() && import_candidates.is_empty() {
        return results;
    }
    if !crate::syntax::parses_python_cells(src) {
        return results;
    }
    validate_default_edit_group(&tree, default_candidates, &mut results);
    if !import_candidates.is_empty() {
        let before_repeats = crate::syntax::repeated_imports(&tree);
        validate_file_edit_group(src, Some(before_repeats), import_candidates, &mut results);
    }
    results
}

/// The rewrite of an inline copy: the site file and reported line, the file that defines the
/// function to call, and its name.
type CallFix = fn((&Path, &Root), usize, (&Path, &Root), &str) -> Option<Vec<ByteEdit>>;

/// Whether `fix` can rewrite the reported site of `check`, an `untangle/inline-project-helper`
/// or `untangle/inline-exported-expression` finding whose second place is the file that
/// defines the function to call.
fn can_plan_call_fix(
    root: &Path,
    files: &[PathBuf],
    sources: &[Option<String>],
    by_shown: &HashMap<String, usize>,
    check: &FeasibilityCheck<'_>,
    fix: CallFix,
) -> bool {
    let diagnostic = check.diagnostic;
    let (Some((_, Some(line))), Some((helper_shown, None)), Some(name)) = (
        diagnostic.places.first(),
        diagnostic.places.get(1),
        diagnostic.symbol.as_deref(),
    ) else {
        return false;
    };
    let Some(&helper_idx) = by_shown.get(helper_shown.as_str()) else {
        return false;
    };
    let (Some(site_src), Some(helper_src)) = (
        sources[check.primary_idx].as_deref(),
        sources[helper_idx].as_deref(),
    ) else {
        return false;
    };
    let site_abs = root.join(&files[check.primary_idx]);
    let helper_abs = root.join(&files[helper_idx]);
    let site_tree = crate::syntax::parse(site_src);
    let helper_tree = crate::syntax::parse(helper_src);
    fix(
        (&site_abs, &site_tree),
        *line,
        (&helper_abs, &helper_tree),
        name,
    )
    .is_some_and(|edits| edits_accepted(site_src, edits))
}

/// The dotted module that `module_text`, imported by `importer`, names. Resolves leading dots
/// against the importer's package.
fn absolute_import(importer: &str, importer_is_package: bool, module_text: &str) -> String {
    let dots = module_text.bytes().take_while(|b| *b == b'.').count();
    if dots == 0 {
        return module_text.to_owned();
    }
    let mut package: Vec<&str> = importer.split('.').collect();
    if !importer_is_package {
        package.pop();
    }
    for _ in 1..dots {
        package.pop();
    }
    let rest = &module_text[dots..];
    if !rest.is_empty() {
        package.push(rest);
    }
    package.join(".")
}

/// Whether the module at `path`, named `module`, imports anything from its own top-level
/// package, anywhere in the file. A module that does not is a leaf of the project's import
/// graph, so importing it can close no import or package cycle.
fn imports_own_project(tree: &Root, module: &str) -> bool {
    let top = module.split('.').next().unwrap_or(module);
    let internal = |name: &str| name == top || name.starts_with(&format!("{top}."));
    tree.root().dfs().any(|node| match &*node.kind() {
        "import_statement" => node.field_children("name").any(|n| {
            let name = n.field("name").unwrap_or(n);
            internal(&name.text())
        }),
        "import_from_statement" => node
            .field("module_name")
            .is_some_and(|m| m.kind() == "relative_import" || internal(&m.text())),
        _ => false,
    })
}

/// Whether `helper_path` sits in a package whose `__init__.py` declares `__all__` and
/// `site_path` lies outside that package, so importing past the facade would raise
/// `untangle/bypassed-package-facade`.
fn behind_facade(site_path: &Path, helper_path: &Path) -> bool {
    let Some(package) = helper_path.parent() else {
        return false;
    };
    !site_path.starts_with(package)
        && std::fs::read_to_string(package.join("__init__.py")).is_ok_and(|s| s.contains("__all__"))
}

/// Whether the top level of `tree` holds `from <module> import <name>`.
fn has_from_import(tree: &Root, path: &Path, module: &str, name: &str) -> bool {
    let importer = crate::imports::module_name(path, Path::is_file).unwrap_or_default();
    let is_package = path.file_stem().is_some_and(|s| s == "__init__");
    tree.root().children().any(|stmt| {
        stmt.kind() == "import_from_statement"
            && stmt
                .field("module_name")
                .is_some_and(|m| absolute_import(&importer, is_package, &m.text()) == module)
            && stmt
                .field_children("name")
                .any(|n| n.kind() == "dotted_name" && n.text() == name)
    })
}

/// Edits that replace the inline copy of `name` reported on `line` with the helper call and
/// import the helper (dynd/xpd#124).
fn fix_inline_project_helper(
    (site_path, site): (&Path, &Root),
    line: usize,
    (helper_path, helper): (&Path, &Root),
    name: &str,
) -> Option<Vec<ByteEdit>> {
    let edit = crate::untangle::inline_helpers::inline_copy_edit(
        &site.root(),
        line,
        &helper.root(),
        name,
    )?;
    call_edits((site_path, site), edit, (helper_path, helper), name)
}

/// Edits that replace the inline copy of the formula `name` reported on `line` with the
/// suggested call, keeping the other terms of a longer sum or product, and import the formula
/// function (dynd/xpd#129).
fn fix_inline_exported_expression(
    (site_path, site): (&Path, &Root),
    line: usize,
    (formula_path, formula): (&Path, &Root),
    name: &str,
) -> Option<Vec<ByteEdit>> {
    let site_module = crate::imports::module_name(site_path, Path::is_file)?;
    let formula_module = crate::imports::module_name(formula_path, Path::is_file)?;
    let edit = crate::untangle::inline_expressions::inline_expression_edit(
        (&site.root(), &site_module),
        line,
        (&formula.root(), &formula_module),
        name,
    )?;
    call_edits((site_path, site), edit, (formula_path, formula), name)
}

/// Edits that write `replacement` over `range` of the site and import `name` from the module at
/// `helper_path`. `None` when the file already binds `name` to something else, the helper's
/// module imports other modules of its project or sits behind a package facade the site is
/// outside of, or a same-module site runs before the helper is defined.
fn call_edits(
    (site_path, site): (&Path, &Root),
    (range, replacement): (Range<usize>, String),
    (helper_path, helper): (&Path, &Root),
    name: &str,
) -> Option<Vec<ByteEdit>> {
    let mut edits = vec![ByteEdit {
        start: range.start,
        end: range.end,
        replacement,
    }];
    if site_path == helper_path {
        let def = helper.root().children().find(|n| {
            n.kind() == "function_definition" && n.field("name").is_some_and(|f| f.text() == name)
        })?;
        let in_function = site
            .root()
            .dfs()
            .find(|n| n.range() == range)?
            .ancestors()
            .any(|n| n.kind() == "function_definition");
        return (in_function || range.start >= def.range().end).then_some(edits);
    }
    let module = crate::imports::module_name(helper_path, Path::is_file)?;
    if has_from_import(site, site_path, &module, name) {
        return Some(edits);
    }
    let binds_name = site
        .root()
        .dfs()
        .any(|n| n.kind() == "identifier" && n.text() == name);
    if binds_name || imports_own_project(helper, &module) || behind_facade(site_path, helper_path) {
        return None;
    }
    let offset = crate::python_ast::module_import_insertion_offset(site, site.source())?;
    if offset > range.start {
        return None;
    }
    edits.push(ByteEdit {
        start: offset,
        end: offset,
        replacement: format!("from {module} import {name}\n"),
    });
    Some(edits)
}

fn resolve_import_from_dotted(
    root: &Path,
    caller_path: &Path,
    module_text: &str,
) -> Option<String> {
    let dots = module_text.bytes().take_while(|b| *b == b'.').count();
    if dots == 0 {
        return (!module_text.is_empty()).then(|| module_text.to_owned());
    }
    let rest = &module_text[dots..];
    let mut dir = caller_path.parent();
    for _ in 1..dots {
        dir = dir.and_then(Path::parent);
    }
    let base_dir = dir?;
    let candidate = if rest.is_empty() {
        base_dir.to_path_buf()
    } else {
        let mut p = base_dir.to_path_buf();
        for seg in rest.split('.') {
            p.push(seg);
        }
        p
    };
    let rel = candidate.strip_prefix(root).ok()?;
    let parts: Vec<&str> = rel
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect();
    (!parts.is_empty()).then(|| parts.join("."))
}

struct SingleUseModuleIndex<'a> {
    abs_root: &'a Path,
    importers_by_target: &'a HashMap<String, Vec<usize>>,
    parsed_files: &'a HashMap<usize, Root>,
    abs_paths: &'a [PathBuf],
}

fn can_plan_single_use_module_indexed(
    index: &SingleUseModuleIndex<'_>,
    helper_idx: usize,
    helper_src: &str,
) -> bool {
    let helper_abs = &index.abs_paths[helper_idx];
    let Some(helper_dotted) = module_dotted_path(index.abs_root, helper_abs) else {
        return false;
    };
    let Some(importer_indices) = index.importers_by_target.get(&helper_dotted) else {
        return false;
    };
    let mut matching = importer_indices
        .iter()
        .copied()
        .filter(|&idx| idx != helper_idx);
    let Some(caller_idx) = matching.next() else {
        return false;
    };
    if matching.next().is_some() {
        return false;
    }
    let Some(caller_tree) = index.parsed_files.get(&caller_idx) else {
        return false;
    };
    let caller_abs = &index.abs_paths[caller_idx];
    let owned_helper;
    let helper_tree = if let Some(tree) = index.parsed_files.get(&helper_idx) {
        tree
    } else {
        owned_helper = crate::syntax::parse(helper_src);
        &owned_helper
    };
    let import_stmt = caller_tree.root().children().find(|child| {
        child.kind() == "import_from_statement"
            && child.field("module_name").is_some_and(|m| {
                import_targets_module(
                    index.abs_root,
                    caller_abs,
                    m.text().as_ref(),
                    &helper_dotted,
                )
            })
    });
    let Some(import_stmt) = import_stmt else {
        return false;
    };
    if caller_tree
        .root()
        .dfs()
        .any(|n| n.kind() == "wildcard_import")
        || helper_tree
            .root()
            .dfs()
            .any(|n| n.kind() == "wildcard_import")
    {
        return false;
    }
    let helper_defs = top_level_defined_names(helper_tree);
    let caller_defs = top_level_defined_names(caller_tree);
    if helper_defs.is_empty() || !helper_defs.is_disjoint(&caller_defs) {
        return false;
    }
    let mut end = import_stmt.range().end;
    if caller_tree.source().as_bytes().get(end) == Some(&b'\n') {
        end += 1;
    }
    let inline_text = format!("\n{}\n", helper_tree.source().trim());
    let caller_end = caller_tree.source().len();
    let edits = vec![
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
    ];
    edits_accepted(caller_tree.source(), edits)
}

/// Whether the workspace fix of `untangle/<rule_name>` rewrites only Python. The rule can also
/// report on other languages, where its fix is never feasible.
fn is_python_codemod(rule_name: &str) -> bool {
    matches!(
        rule_name,
        "default-argument"
            | "bypassed-package-facade"
            | "import-cycle"
            | "single-use-wrapper"
            | "single-use-module"
            | "inline-project-helper"
            | "inline-exported-expression"
    )
}

/// Evaluates `untangle/*` workspace-fix feasibility in parallel with per-file parse reuse and
/// batched syntax validation.
pub(crate) fn evaluate_feasibility_batch(
    root: &Path,
    files: &[PathBuf],
    sources: &[Option<String>],
    by_shown: &HashMap<String, usize>,
    checks: &[FeasibilityCheck<'_>],
) -> Vec<bool> {
    let mut results = vec![true; checks.len()];
    if checks.is_empty() {
        return results;
    }
    let mut file_local_groups: HashMap<usize, Vec<(usize, &FeasibilityCheck<'_>)>> = HashMap::new();
    let mut cycle_checks: Vec<(usize, &FeasibilityCheck<'_>)> = Vec::new();
    let mut wrapper_checks: Vec<(usize, &FeasibilityCheck<'_>)> = Vec::new();
    let mut module_checks: Vec<(usize, &FeasibilityCheck<'_>)> = Vec::new();
    for (idx, check) in checks.iter().enumerate() {
        if is_python_codemod(check.rule_name)
            && crate::source::language_of(&files[check.primary_idx])
                != ast_grep_language::SupportLang::Python
        {
            results[idx] = false;
            continue;
        }
        let call_fix: Option<CallFix> = match check.rule_name {
            "inline-project-helper" => Some(fix_inline_project_helper),
            "inline-exported-expression" => Some(fix_inline_exported_expression),
            _ => None,
        };
        if let Some(fix) = call_fix {
            results[idx] = can_plan_call_fix(root, files, sources, by_shown, check, fix);
            continue;
        }
        match check.rule_name {
            "default-argument" | "bypassed-package-facade" => {
                file_local_groups
                    .entry(check.primary_idx)
                    .or_default()
                    .push((idx, check));
            }
            "import-cycle" => cycle_checks.push((idx, check)),
            "single-use-wrapper" => wrapper_checks.push((idx, check)),
            "single-use-module" => module_checks.push((idx, check)),
            _ => {}
        }
    }

    if !file_local_groups.is_empty() {
        let groups: Vec<(usize, Vec<(usize, &FeasibilityCheck<'_>)>)> =
            file_local_groups.into_iter().collect();
        let local_outcomes: Vec<Vec<(usize, bool)>> = crate::scan::par_map_lpt(
            &groups,
            |(file_idx, _)| sources[*file_idx].as_deref().map_or(0, str::len),
            |(file_idx, group)| {
                let Some(src) = sources[*file_idx].as_deref() else {
                    return group.iter().map(|(idx, _)| (*idx, false)).collect();
                };
                evaluate_file_local_checks(src, group)
            },
        );
        for group_out in local_outcomes {
            for (idx, ok) in group_out {
                results[idx] = ok;
            }
        }
    }

    if !cycle_checks.is_empty() {
        let cycle_outcomes: Vec<(usize, bool)> = cycle_checks
            .into_par_iter()
            .map(|(idx, check)| {
                let candidates: Vec<(&str, Option<usize>)> = check
                    .diagnostic
                    .places
                    .iter()
                    .filter_map(|(shown, line)| {
                        let &file_idx = by_shown.get(shown.as_str())?;
                        Some((sources[file_idx].as_deref()?, *line))
                    })
                    .collect();
                (idx, can_plan_import_cycle(&candidates))
            })
            .collect();
        for (idx, ok) in cycle_outcomes {
            results[idx] = ok;
        }
    }

    if !wrapper_checks.is_empty() || !module_checks.is_empty() {
        let abs_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let abs_paths: Vec<PathBuf> = files
            .par_iter()
            .map(|file| {
                std::fs::canonicalize(root.join(file)).unwrap_or_else(|_| abs_root.join(file))
            })
            .collect();
        if !wrapper_checks.is_empty() {
            evaluate_wrapper_checks(sources, by_shown, &abs_paths, wrapper_checks, &mut results);
        }
        if !module_checks.is_empty() {
            evaluate_module_checks(&abs_root, sources, &abs_paths, module_checks, &mut results);
        }
    }

    results
}

fn evaluate_wrapper_checks(
    sources: &[Option<String>],
    by_shown: &HashMap<String, usize>,
    abs_paths: &[PathBuf],
    wrapper_checks: Vec<(usize, &FeasibilityCheck<'_>)>,
    results: &mut [bool],
) {
    let wrapper_outcomes: Vec<(usize, bool)> = wrapper_checks
        .into_par_iter()
        .map(|(idx, check)| {
            let Some(def_src) = sources[check.primary_idx].as_deref() else {
                return (idx, false);
            };
            let Some(wrapper_name) = check.diagnostic.symbol.as_deref() else {
                return (idx, false);
            };
            let def_line = check
                .diagnostic
                .places
                .first()
                .and_then(|(_, line)| *line)
                .unwrap_or(1);
            let Some((caller_shown, caller_line)) = check.diagnostic.places.get(1) else {
                return (idx, false);
            };
            let Some(&caller_idx) = by_shown.get(caller_shown.as_str()) else {
                return (idx, false);
            };
            let def_abs = &abs_paths[check.primary_idx];
            if def_abs != &abs_paths[caller_idx] {
                return (idx, false);
            }
            let mentioned_elsewhere = sources.iter().enumerate().any(|(other_idx, src)| {
                other_idx != check.primary_idx
                    && src
                        .as_deref()
                        .is_some_and(|text| text.contains(wrapper_name))
                    && &abs_paths[other_idx] != def_abs
            });
            if mentioned_elsewhere {
                return (idx, false);
            }
            let tree = crate::syntax::parse(def_src);
            let ok =
                fix_single_use_wrapper(&tree, def_line, caller_line.unwrap_or(1), wrapper_name)
                    .is_some_and(|edits| edits_accepted(def_src, edits));
            (idx, ok)
        })
        .collect();
    for (idx, ok) in wrapper_outcomes {
        results[idx] = ok;
    }
}

fn evaluate_module_checks(
    abs_root: &Path,
    sources: &[Option<String>],
    abs_paths: &[PathBuf],
    module_checks: Vec<(usize, &FeasibilityCheck<'_>)>,
    results: &mut [bool],
) {
    let wanted_targets: HashSet<String> = module_checks
        .iter()
        .filter_map(|(_, check)| module_dotted_path(abs_root, &abs_paths[check.primary_idx]))
        .collect();
    let parsed_with_imports: Vec<(usize, Root, Vec<String>)> = sources
        .par_iter()
        .enumerate()
        .filter_map(|(file_idx, src)| {
            let text = src.as_deref()?;
            if !text.contains("from") {
                return None;
            }
            let tree = crate::syntax::parse(text);
            let caller_abs = &abs_paths[file_idx];
            let mut targets = Vec::new();
            for child in tree.root().children() {
                if child.kind() == "import_from_statement"
                    && let Some(module_node) = child.field("module_name")
                    && let Some(dotted) = resolve_import_from_dotted(
                        abs_root,
                        caller_abs,
                        module_node.text().as_ref(),
                    )
                    && wanted_targets.contains(&dotted)
                {
                    targets.push(dotted);
                }
            }
            if targets.is_empty() {
                return None;
            }
            Some((file_idx, tree, targets))
        })
        .collect();
    let mut importers_by_target: HashMap<String, Vec<usize>> = HashMap::new();
    let mut parsed_files: HashMap<usize, Root> = HashMap::with_capacity(parsed_with_imports.len());
    for (file_idx, tree, targets) in parsed_with_imports {
        for target in targets {
            importers_by_target
                .entry(target)
                .or_default()
                .push(file_idx);
        }
        parsed_files.insert(file_idx, tree);
    }
    let module_index = SingleUseModuleIndex {
        abs_root,
        importers_by_target: &importers_by_target,
        parsed_files: &parsed_files,
        abs_paths,
    };
    let module_outcomes: Vec<(usize, bool)> = module_checks
        .into_par_iter()
        .map(|(idx, check)| {
            let Some(helper_src) = sources[check.primary_idx].as_deref() else {
                return (idx, false);
            };
            let ok =
                can_plan_single_use_module_indexed(&module_index, check.primary_idx, helper_src);
            (idx, ok)
        })
        .collect();
    for (idx, ok) in module_outcomes {
        results[idx] = ok;
    }
}

fn find_import_from_in_span<'t>(node: Node<'t>, span: &Range<usize>) -> Option<Node<'t>> {
    let range = node.range();
    if range.end <= span.start || range.start >= span.end {
        return None;
    }
    if node.kind() == "import_from_statement" && span.contains(&range.start) {
        return Some(node);
    }
    for child in node.children() {
        if let Some(found) = find_import_from_in_span(child, span) {
            return Some(found);
        }
    }
    None
}

/// The edit that cuts the absolute module of the `from ... import` statement on `line` back to
/// `facade`, which exports every name the statement imports. `facade` is a module name below the
/// import root, so the written prefix before it stays.
fn fix_facade_import(tree: &Root, line: usize, facade: &str) -> Option<Vec<ByteEdit>> {
    let span = line_range(tree.source(), line)?;
    fix_facade_import_span(tree, &span, facade)
}

fn fix_facade_import_span(tree: &Root, span: &Range<usize>, facade: &str) -> Option<Vec<ByteEdit>> {
    let statement = find_import_from_in_span(tree.root(), span)?;
    let module = statement.field("module_name")?;
    if module.kind() != "dotted_name" {
        return None;
    }
    let written = module.text();
    let segments: Vec<&str> = written.split('.').collect();
    let wanted: Vec<&str> = facade.split('.').collect();
    let end = (0..segments.len().checked_sub(wanted.len())?)
        .rev()
        .find(|&at| segments[at..at + wanted.len()] == wanted[..])?
        + wanted.len();
    let range = module.range();
    Some(vec![ByteEdit {
        start: range.start,
        end: range.end,
        replacement: segments[..end].join("."),
    }])
}

/// Whether `untangle/import-cycle` has a `TYPE_CHECKING`-eligible edge among `candidates`.
fn can_plan_import_cycle(candidates: &[(&str, Option<usize>)]) -> bool {
    candidates.iter().any(|(src, line)| {
        let tree = crate::syntax::parse(src);
        fix_type_checking_import_cycle(&tree, *line).is_some_and(|edits| edits_accepted(src, edits))
    })
}

fn collect_exclusive_candidate_files(
    root: &Path,
    issues: &[Issue],
    allowed: Applicability,
) -> BTreeSet<PathBuf> {
    let mut exclusive = BTreeSet::new();
    if allowed < Applicability::Unsafe {
        return exclusive;
    }
    for issue in issues {
        if issue.id.package() != "untangle"
            || !matches!(
                issue.id.name(),
                "import-cycle" | "single-use-wrapper" | "single-use-module"
            )
        {
            continue;
        }
        let abs = std::fs::canonicalize(root.join(&issue.file))
            .unwrap_or_else(|_| root.join(&issue.file));
        exclusive.insert(abs);
        for rel in &issue.related {
            let rel_abs = std::fs::canonicalize(root.join(&rel.file))
                .unwrap_or_else(|_| root.join(&rel.file));
            exclusive.insert(rel_abs);
        }
    }
    exclusive
}

struct SequentialPlanState<'a> {
    root: &'a Path,
    sources: &'a BTreeMap<PathBuf, Root>,
    selected: &'a BTreeSet<PathBuf>,
    allowed: Applicability,
    exclusive_files: BTreeSet<PathBuf>,
    batched_edits: BTreeMap<PathBuf, Vec<(String, ByteEdit)>>,
    before_checks: BTreeMap<PathBuf, BeforeSyntax>,
    out: Vec<PlannedUntangle>,
}

impl SequentialPlanState<'_> {
    fn before_syntax(&mut self, abs: &Path, tree: &Root) -> BeforeSyntax {
        *self
            .before_checks
            .entry(abs.to_path_buf())
            .or_insert_with(|| BeforeSyntax {
                parses: crate::syntax::parses_python_cells(tree.source()),
                repeats: crate::syntax::repeated_imports(tree),
            })
    }

    fn process_issue(&mut self, abs: &Path, issue: &Issue) {
        if self.exclusive_files.contains(abs) {
            return;
        }
        let Some(tree) = self.sources.get(abs) else {
            return;
        };
        let line = issue.position.map_or(1, |p| p.line);
        let rule_id = issue.id.to_string();
        match issue.id.name() {
            "default-argument" => {
                if let Some(kw_name) = issue.symbol.as_deref()
                    && let Some(edits) = fix_default_argument(tree, line, kw_name)
                {
                    let before = self.before_syntax(abs, tree);
                    if edits_accepted_with_before(
                        tree.source(),
                        before,
                        edits.clone(),
                        ImportRepeatCheck::Skip,
                    ) {
                        push_non_overlapping(&mut self.batched_edits, abs, &rule_id, edits);
                    }
                }
            }
            "bypassed-package-facade" if self.allowed >= Applicability::Unsafe => {
                if let Some(facade) = issue.symbol.as_deref()
                    && let Some(edits) = fix_facade_import(tree, line, facade)
                {
                    let before = self.before_syntax(abs, tree);
                    if edits_accepted_with_before(
                        tree.source(),
                        before,
                        edits.clone(),
                        ImportRepeatCheck::Verify,
                    ) {
                        push_non_overlapping(&mut self.batched_edits, abs, &rule_id, edits);
                    }
                }
            }
            name @ ("inline-project-helper" | "inline-exported-expression")
                if self.allowed >= Applicability::Unsafe =>
            {
                let fix: CallFix = if name == "inline-project-helper" {
                    fix_inline_project_helper
                } else {
                    fix_inline_exported_expression
                };
                let helper_abs = issue
                    .related
                    .first()
                    .filter(|helper| helper.position.is_none())
                    .map(|helper| {
                        std::fs::canonicalize(self.root.join(&helper.file))
                            .unwrap_or_else(|_| self.root.join(&helper.file))
                    });
                if let Some(helper_abs) = helper_abs
                    && let Some(helper_tree) = self.sources.get(&helper_abs)
                    && let Some(name) = issue.symbol.as_deref()
                    && let Some(mut edits) =
                        fix((abs, tree), line, (&helper_abs, helper_tree), name)
                {
                    let before = self.before_syntax(abs, tree);
                    if let Some(batched) = self.batched_edits.get(abs) {
                        edits.retain(|edit| {
                            edit.start != edit.end
                                || !batched.iter().any(|(_, existing)| {
                                    existing.start == edit.start
                                        && existing.end == edit.end
                                        && existing.replacement == edit.replacement
                                })
                        });
                    }
                    if edits_accepted_with_before(
                        tree.source(),
                        before,
                        edits.clone(),
                        ImportRepeatCheck::Verify,
                    ) {
                        push_non_overlapping(&mut self.batched_edits, abs, &rule_id, edits);
                    }
                }
            }
            "import-cycle" if self.allowed >= Applicability::Unsafe => {
                let ctx = UntanglePlanCtx {
                    root: self.root,
                    sources: self.sources,
                    selected: self.selected,
                    batched_edits: &self.batched_edits,
                };
                if let Some(planned) = plan_import_cycle_mutation(
                    &ctx,
                    issue,
                    abs,
                    &rule_id,
                    &mut self.exclusive_files,
                ) {
                    self.out.push(planned);
                }
            }
            "single-use-wrapper"
                if self.allowed >= Applicability::Unsafe
                    && !self.batched_edits.contains_key(abs) =>
            {
                let ctx = UntanglePlanCtx {
                    root: self.root,
                    sources: self.sources,
                    selected: self.selected,
                    batched_edits: &self.batched_edits,
                };
                if let Some(planned) = plan_single_use_wrapper_mutation(
                    &ctx,
                    issue,
                    abs,
                    tree,
                    &rule_id,
                    &mut self.exclusive_files,
                ) {
                    self.out.push(planned);
                }
            }
            "single-use-module"
                if self.allowed >= Applicability::Unsafe
                    && !self.batched_edits.contains_key(abs) =>
            {
                if let Some(planned) = plan_single_use_mutation(
                    self.root,
                    self.sources,
                    abs,
                    tree,
                    &rule_id,
                    &mut self.exclusive_files,
                    &self.batched_edits,
                ) {
                    self.out.push(planned);
                }
            }
            _ => {}
        }
    }
}

/// Plans deterministic Python workspace mutations for `untangle/*` issues reported by Stage B.
pub(crate) fn plan_untangle_mutations(
    root: &Path,
    sources: &BTreeMap<PathBuf, Root>,
    selected: &BTreeSet<PathBuf>,
    issues: &[Issue],
    allowed: Applicability,
) -> Vec<PlannedUntangle> {
    use rayon::prelude::*;

    let has_exclusive_candidate = collect_exclusive_candidate_files(root, issues, allowed);
    let mut fast_batch_by_file: BTreeMap<PathBuf, Vec<&Issue>> = BTreeMap::new();
    let mut remaining_issues: Vec<(PathBuf, &Issue)> = Vec::new();
    for issue in issues {
        if issue.id.package() != "untangle" {
            continue;
        }
        let abs = std::fs::canonicalize(root.join(&issue.file))
            .unwrap_or_else(|_| root.join(&issue.file));
        if (!selected.is_empty() && !selected.contains(&abs)) || !sources.contains_key(&abs) {
            continue;
        }
        let is_local_batch = issue.id.name() == "default-argument"
            || (issue.id.name() == "bypassed-package-facade" && allowed >= Applicability::Unsafe);
        if is_local_batch && !has_exclusive_candidate.contains(&abs) {
            fast_batch_by_file.entry(abs).or_default().push(issue);
        } else {
            remaining_issues.push((abs, issue));
        }
    }
    let fast_files: Vec<(PathBuf, Vec<&Issue>)> = fast_batch_by_file.into_iter().collect();
    let fast_planned: Vec<PlannedUntangle> = fast_files
        .par_iter()
        .filter_map(|(abs, file_issues)| {
            plan_fast_local_file_batch(abs, sources.get(abs)?, file_issues)
        })
        .collect();
    let mut state = SequentialPlanState {
        root,
        sources,
        selected,
        allowed,
        exclusive_files: BTreeSet::new(),
        batched_edits: BTreeMap::new(),
        before_checks: BTreeMap::new(),
        out: Vec::new(),
    };
    for (abs, issue) in remaining_issues {
        state.process_issue(&abs, issue);
    }
    let mut out = state.out;
    flush_batched_edits(state.batched_edits, &mut out);
    out.extend(fast_planned);
    out
}

fn plan_fast_local_file_batch(
    abs: &Path,
    tree: &Root,
    file_issues: &[&Issue],
) -> Option<PlannedUntangle> {
    let mut candidate_items: Vec<(String, Vec<ByteEdit>, ImportRepeatCheck)> = Vec::new();
    for issue in file_issues {
        let line = issue.position.map_or(1, |p| p.line);
        let rule_id = issue.id.to_string();
        let (edits, check_imports) = match issue.id.name() {
            "default-argument" => {
                let Some(kw_name) = issue.symbol.as_deref() else {
                    continue;
                };
                let Some(edits) = fix_default_argument(tree, line, kw_name) else {
                    continue;
                };
                (edits, ImportRepeatCheck::Skip)
            }
            "bypassed-package-facade" => {
                let Some(facade) = issue.symbol.as_deref() else {
                    continue;
                };
                let Some(edits) = fix_facade_import(tree, line, facade) else {
                    continue;
                };
                (edits, ImportRepeatCheck::Verify)
            }
            _ => continue,
        };
        candidate_items.push((rule_id, edits, check_imports));
    }
    if candidate_items.is_empty() {
        return None;
    }
    let src = tree.source();
    if !crate::syntax::parses_python_cells(src) {
        return None;
    }
    let has_facade = candidate_items
        .iter()
        .any(|(_, _, check)| *check == ImportRepeatCheck::Verify);
    let before = BeforeSyntax {
        parses: true,
        repeats: if has_facade {
            crate::syntax::repeated_imports(tree)
        } else {
            0
        },
    };
    let mut combined: Vec<(String, ByteEdit)> = Vec::new();
    for (rule_id, edits, _) in &candidate_items {
        let overlaps = edits.iter().any(|cand| {
            combined
                .iter()
                .any(|(_, existing)| cand.start < existing.end && existing.start < cand.end)
        });
        if !overlaps {
            for edit in edits {
                combined.push((rule_id.clone(), edit.clone()));
            }
        }
    }
    if combined.is_empty() {
        return None;
    }
    let all_edits: Vec<ByteEdit> = combined.iter().map(|(_, e)| e.clone()).collect();
    let next = apply_byte_edits(src, all_edits.clone());
    if next != src && crate::syntax::parses_python_cells(&next) {
        let parsed = crate::syntax::parse(&next);
        if !has_facade || crate::syntax::repeated_imports(&parsed) <= before.repeats {
            let primary_rule = combined
                .iter()
                .map(|(r, _)| r.as_str())
                .min()
                .unwrap_or("untangle/default-argument")
                .to_owned();
            return Some(PlannedUntangle {
                rule: primary_rule,
                mutations: vec![UntangleMutation::ValidatedEdit {
                    path: abs.to_path_buf(),
                    edits: all_edits,
                    parsed,
                }],
            });
        }
    }
    let mut fallback_batched: BTreeMap<PathBuf, Vec<(String, ByteEdit)>> = BTreeMap::new();
    for (rule_id, edits, check_imports) in candidate_items {
        if edits_accepted_with_before(src, before, edits.clone(), check_imports) {
            push_non_overlapping(&mut fallback_batched, abs, &rule_id, edits);
        }
    }
    let mut fallback_out = Vec::new();
    flush_batched_edits(fallback_batched, &mut fallback_out);
    fallback_out.into_iter().next()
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

fn plan_single_use_wrapper_mutation(
    ctx: &UntanglePlanCtx<'_>,
    issue: &Issue,
    abs: &Path,
    tree: &Root,
    rule_id: &str,
    exclusive_files: &mut BTreeSet<PathBuf>,
) -> Option<PlannedUntangle> {
    let wrapper_name = issue.symbol.as_deref()?;
    let def_line = issue.position.map_or(1, |p| p.line);
    let caller = issue.related.first()?;
    let caller_abs = std::fs::canonicalize(ctx.root.join(&caller.file))
        .unwrap_or_else(|_| ctx.root.join(&caller.file));
    if caller_abs != abs {
        return None;
    }
    let caller_line = caller.position.map_or(1, |p| p.line);
    let mentioned_elsewhere = ctx
        .sources
        .iter()
        .any(|(path, other)| path != abs && other.source().contains(wrapper_name));
    if mentioned_elsewhere {
        return None;
    }
    let edits = fix_single_use_wrapper(tree, def_line, caller_line, wrapper_name)?;
    if !edits_accepted(tree.source(), edits.clone()) {
        return None;
    }
    exclusive_files.insert(abs.to_path_buf());
    Some(PlannedUntangle {
        rule: rule_id.to_owned(),
        mutations: vec![UntangleMutation::Edit {
            path: abs.to_path_buf(),
            edits,
        }],
    })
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
        UntangleMutation::Edit { path, .. }
        | UntangleMutation::ValidatedEdit { path, .. }
        | UntangleMutation::DeleteFile { path } => batched_edits.contains_key(path),
    });
    if touches_batched {
        return None;
    }
    let all_valid = mutations.iter().all(|m| match m {
        UntangleMutation::Edit { path, edits } => sources
            .get(path)
            .is_some_and(|before| edits_accepted(before.source(), edits.clone())),
        UntangleMutation::ValidatedEdit { .. } | UntangleMutation::DeleteFile { .. } => true,
    });
    if !all_valid {
        return None;
    }
    for m in &mutations {
        match m {
            UntangleMutation::Edit { path, .. }
            | UntangleMutation::ValidatedEdit { path, .. }
            | UntangleMutation::DeleteFile { path } => {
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

fn collect_default_arg_calls<'t>(
    node: &Node<'t>,
    span: &Range<usize>,
    kw_name: &str,
    out: &mut Vec<Node<'t>>,
) {
    if out.len() >= 2 {
        return;
    }
    let range = node.range();
    if range.end <= span.start || range.start >= span.end {
        return;
    }
    if node.kind() == "call"
        && node.field("arguments").is_some_and(|arguments| {
            arguments.children().any(|arg| {
                arg.kind() == "keyword_argument"
                    && arg.range().start >= span.start
                    && arg.range().start < span.end
                    && arg.field("name").is_some_and(|n| n.text() == kw_name)
            })
        })
    {
        out.push(node.clone());
        if out.len() >= 2 {
            return;
        }
    }
    for child in node.children() {
        collect_default_arg_calls(&child, span, kw_name, out);
        if out.len() >= 2 {
            return;
        }
    }
}

/// The edit that strips `kw_name` from the one call on `line` that passes it.
///
/// The finding names only a line and a keyword. When two calls on that line pass the
/// keyword, as in `np.sum(np.stack(xs, axis=0), axis=0)`, the default may belong to either
/// one, so this returns `None` and the finding keeps its plan instead of losing the wrong
/// keyword.
fn fix_default_argument(tree: &Root, line: usize, kw_name: &str) -> Option<Vec<ByteEdit>> {
    let span = line_range(tree.source(), line)?;
    fix_default_argument_span(tree, &span, kw_name)
}

fn fix_default_argument_span(
    tree: &Root,
    span: &Range<usize>,
    kw_name: &str,
) -> Option<Vec<ByteEdit>> {
    let src = tree.source();
    let spec = CallEditSpec {
        delete_kwarg: vec![kw_name.to_owned()],
        ..CallEditSpec::default()
    };
    let mut candidates = Vec::new();
    collect_default_arg_calls(&tree.root(), span, kw_name, &mut candidates);
    if candidates.len() != 1 {
        return None;
    }
    let node = candidates.pop()?;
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

/// One argument of the wrapped call: a wrapper parameter or a plain literal.
enum WrapperArgSlot {
    ParamPositional(String),
    ParamKeyword { kw: String, param: String },
    LiteralText(String),
}

/// A single-use wrapper whose sole call can be redirected to its target without changing
/// evaluation order or name resolution.
struct ProvenWrapper {
    params: Vec<String>,
    callee: String,
    slots: Vec<WrapperArgSlot>,
    returns_value: bool,
}

fn is_plain_python_literal(node: &Node<'_>) -> bool {
    match node.kind().as_ref() {
        "integer" | "float" | "true" | "false" | "none" => true,
        "string" => crate::syntax::python_string_literal(node).is_some(),
        "unary_operator" => node
            .field("argument")
            .is_some_and(|inner| matches!(inner.kind().as_ref(), "integer" | "float")),
        _ => false,
    }
}

/// Parses `def wrapper(a, b): return target(b=b, a=a, flag=True)` into a [`ProvenWrapper`].
///
/// The target must be a plain name bound once in the module at top level, so no local, class or
/// comprehension scope can shadow it at the caller and no call can rebind it. Every parameter is
/// passed once and the remaining arguments are literals.
fn parse_proven_wrapper<'a>(
    tree: &'a Root,
    def_line: usize,
    wrapper_name: &str,
) -> Option<(Node<'a>, ProvenWrapper)> {
    let target_row = def_line.checked_sub(1)?;
    let func = tree.root().children().find(|child| {
        child.kind() == "function_definition"
            && child.start_pos().line() == target_row
            && child
                .field("name")
                .is_some_and(|n| n.text() == wrapper_name)
    })?;
    if func.children().any(|c| c.kind() == "async")
        || func
            .dfs()
            .any(|n| matches!(n.kind().as_ref(), "yield" | "await"))
    {
        return None;
    }
    let params = wrapper_parameters(&func)?;
    let body = func.field("body")?;
    let mut executable = body
        .named_children()
        .filter(|stmt| stmt.kind() != "comment")
        .skip_while(crate::python_ast::is_docstring);
    let only = executable.next()?;
    if executable.next().is_some() {
        return None;
    }
    let returns_value = match only.kind().as_ref() {
        "return_statement" => true,
        "expression_statement" => false,
        _ => return None,
    };
    let call = only
        .named_children()
        .next()
        .filter(|n| n.kind() == "call")?;
    let callee = call
        .field("function")
        .filter(|f| f.kind() == "identifier")?
        .text()
        .into_owned();
    if callee == wrapper_name || params.contains(&callee) || !stable_target(tree, &callee, None) {
        return None;
    }
    let arg_list = call
        .field("arguments")
        .filter(|a| a.kind() == "argument_list")?;
    let mut slots = Vec::new();
    let mut passed: Vec<String> = Vec::new();
    let names: BTreeSet<_> = params.iter().map(String::as_str).collect();
    for arg in arg_list.named_children() {
        match arg.kind().as_ref() {
            "comment" => {}
            "identifier" if names.contains(arg.text().as_ref()) => {
                let name = pass_once(arg.text().into_owned(), &mut passed)?;
                slots.push(WrapperArgSlot::ParamPositional(name));
            }
            "keyword_argument" => {
                let kw = arg.field("name")?.text().into_owned();
                let val = arg.field("value")?;
                if val.kind() == "identifier" && names.contains(val.text().as_ref()) {
                    let param = pass_once(val.text().into_owned(), &mut passed)?;
                    slots.push(WrapperArgSlot::ParamKeyword { kw, param });
                } else if is_plain_python_literal(&val) {
                    slots.push(WrapperArgSlot::LiteralText(arg.text().into_owned()));
                } else {
                    return None;
                }
            }
            _ if is_plain_python_literal(&arg) => {
                slots.push(WrapperArgSlot::LiteralText(arg.text().into_owned()));
            }
            _ => return None,
        }
    }
    if passed.len() != params.len() {
        return None;
    }
    Some((
        func,
        ProvenWrapper {
            params,
            callee,
            slots,
            returns_value,
        },
    ))
}

fn wrapper_parameters(func: &Node<'_>) -> Option<Vec<String>> {
    let mut params = Vec::new();
    for param in func.field("parameters")?.named_children() {
        if param.kind() == "comment" {
            continue;
        }
        let ident = match param.kind().as_ref() {
            "identifier" => param,
            "typed_parameter" => param
                .named_children()
                .next()
                .filter(|first| first.kind() == "identifier")?,
            _ => return None,
        };
        params.push(ident.text().into_owned());
    }
    if params.is_empty() {
        return None;
    }
    Some(params)
}

/// Records that a wrapper parameter is forwarded, refusing a parameter forwarded twice.
fn pass_once(name: String, passed: &mut Vec<String>) -> Option<String> {
    if passed.contains(&name) {
        return None;
    }
    passed.push(name.clone());
    Some(name)
}

/// Redirects the sole call of a proven wrapper to its target, keeping the wrapper definition.
///
/// Caller arguments must be names or literals: evaluating them cannot run code, so looking the
/// target up before them, as the redirected call does, is unobservable.
fn fix_single_use_wrapper(
    tree: &Root,
    def_line: usize,
    caller_line: usize,
    wrapper_name: &str,
) -> Option<Vec<ByteEdit>> {
    if reflective(tree)
        || tree.root().dfs().any(|node| {
            node.kind() == "string"
                && crate::syntax::python_string_literal(&node)
                    .is_some_and(|val| val.rsplit(['.', ':']).next() == Some(wrapper_name))
        })
    {
        return None;
    }
    let (func, wrapper) = parse_proven_wrapper(tree, def_line, wrapper_name)?;
    let def_name_range = func.field("name")?.range();
    let mut uses = identifiers(tree, wrapper_name)
        .filter(|node| !label(node) && node.range() != def_name_range);
    let sole_use = uses.next()?;
    if uses.next().is_some() || binds(&sole_use) {
        return None;
    }
    let call = sole_use.parent().filter(|parent| {
        parent.kind() == "call"
            && parent
                .field("function")
                .is_some_and(|callee| callee.range() == sole_use.range())
    })?;
    if call.start_pos().line() + 1 != caller_line
        || !wrapper.returns_value
            && call
                .parent()
                .is_none_or(|parent| parent.kind() != "expression_statement")
    {
        return None;
    }
    let call_args = call
        .field("arguments")
        .filter(|a| a.kind() == "argument_list")?;
    let mut bound: BTreeMap<&str, String> = BTreeMap::new();
    let mut positional = wrapper.params.iter();
    let names: BTreeSet<_> = wrapper.params.iter().map(String::as_str).collect();
    let mut seen_kw = false;
    for arg in call_args.named_children() {
        if arg.kind() == "comment" {
            continue;
        }
        let (param, value) = if arg.kind() == "keyword_argument" {
            seen_kw = true;
            let kw = arg.field("name")?.text();
            let param = names.get(kw.as_ref())?;
            (*param, arg.field("value")?)
        } else if seen_kw {
            return None;
        } else {
            (positional.next()?.as_str(), arg)
        };
        if value.kind() != "identifier" && !is_plain_python_literal(&value) {
            return None;
        }
        if bound.insert(param, value.text().into_owned()).is_some() {
            return None;
        }
    }
    if bound.len() != wrapper.params.len() {
        return None;
    }
    let rendered: Vec<String> = wrapper
        .slots
        .iter()
        .map(|slot| match slot {
            WrapperArgSlot::ParamPositional(param) => bound[param.as_str()].clone(),
            WrapperArgSlot::ParamKeyword { kw, param } => format!("{kw}={}", bound[param.as_str()]),
            WrapperArgSlot::LiteralText(lit) => lit.clone(),
        })
        .collect();
    Some(vec![ByteEdit {
        start: call.range().start,
        end: call.range().end,
        replacement: format!("{}({})", wrapper.callee, rendered.join(", ")),
    }])
}
