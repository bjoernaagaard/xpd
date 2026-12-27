//! Workspace-level codemods for `untangle/*` findings (`default-argument`, `unreferenced`,
//! `import-cycle`, `orphaned-module`, `single-use-module`, `single-use-wrapper`,
//! `bypassed-package-facade`, `inline-project-helper`, `inline-exported-expression`).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use rayon::prelude::*;
use xpd_python::{PyNode, SynField, SynKind, SyntaxView};
use xpd_rules::workspace::{TextEdit, default_args, fixes};
use xpd_wire::Applicability;

use super::files::{ByteEdit, apply_byte_edits};
use super::imports::{repeated_imports, repeated_imports_in_source};
use super::python_workspace::{ParsedPythonFile, Sources};
use crate::discovery::is_notebook;
use crate::workspace_analysis::WorkspaceDiagnostic;

/// One reported finding that a workspace fix may settle.
#[derive(Debug, Clone)]
pub struct PlanIssue<'a> {
    pub package: &'a str,
    pub rule_name: &'a str,
    /// The full ID of the rule, such as `untangle/import-cycle`.
    pub rule_id: String,
    /// The reported file, relative to the root of the plan.
    pub file: &'a Path,
    pub line: Option<usize>,
    pub symbol: Option<&'a str>,
    /// The other places of the finding. A place without a line stands for a whole file.
    pub related: Vec<(&'a Path, Option<usize>)>,
}

fn byte_edits(edits: Vec<TextEdit>) -> Vec<ByteEdit> {
    edits
        .into_iter()
        .map(|(range, replacement)| ByteEdit {
            start: range.start,
            end: range.end,
            replacement,
        })
        .collect()
}

/// One file-level workspace mutation produced by an `untangle/*` codemod.
pub enum UntangleMutation {
    Edit {
        path: PathBuf,
        edits: Vec<ByteEdit>,
    },
    ValidatedEdit {
        path: PathBuf,
        edits: Vec<ByteEdit>,
        source: String,
    },
    DeleteFile {
        path: PathBuf,
    },
}

/// One planned `untangle/*` fix with its rule ID and resulting file mutations.
pub struct PlannedUntangle {
    pub rule: String,
    pub mutations: Vec<UntangleMutation>,
}

fn edits_change_source(src: &str, edits: &[ByteEdit]) -> bool {
    edits
        .iter()
        .any(|edit| src.get(edit.start..edit.end) != Some(edit.replacement.as_str()))
}

fn edits_accepted(src: &str, edits: &[ByteEdit]) -> bool {
    let next = apply_byte_edits(src, edits);
    next != src
        && xpd_python::parses_python_cells(src)
        && xpd_python::parses_python_cells(&next)
        && repeated_imports_in_source(&next) <= repeated_imports_in_source(src)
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
    edits: &[ByteEdit],
    check_imports: ImportRepeatCheck,
) -> bool {
    if !before.parses {
        return false;
    }
    let next = apply_byte_edits(src, edits);
    if next == src || !xpd_python::parses_python_cells(&next) {
        return false;
    }
    check_imports == ImportRepeatCheck::Skip || repeated_imports_in_source(&next) <= before.repeats
}

/// One Stage B feasibility check dispatched in batch by [`evaluate_feasibility_batch`].
pub struct FeasibilityCheck<'a> {
    pub rule_name: &'a str,
    pub diagnostic: &'a WorkspaceDiagnostic,
    pub primary_idx: usize,
    /// Whether the primary file is Python, by its language and not only by its name.
    pub is_python: bool,
}

fn edit_overlaps(a: &ByteEdit, b: &ByteEdit) -> bool {
    if a.start == a.end && b.start == b.end {
        a.start == b.start
    } else {
        a.start < b.end && b.start < a.end
    }
}

fn edits_overlap(a: &[ByteEdit], b: &[ByteEdit]) -> bool {
    a.iter().any(|ea| b.iter().any(|eb| edit_overlaps(ea, eb)))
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
    let after = apply_byte_edits(src, &combined);
    let ok = xpd_python::parses_python_cells(&after)
        && before_repeats.is_none_or(|before| repeated_imports_in_source(&after) <= before);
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

fn partition_non_overlapping(
    candidates: Vec<(usize, Vec<ByteEdit>)>,
) -> Vec<Vec<(usize, Vec<ByteEdit>)>> {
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
    layers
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
    for layer in partition_non_overlapping(candidates) {
        validate_edit_batch(src, before_repeats, &layer, results);
    }
}

fn enclosing_clean_top_stmt(tree: PyNode<'_>, edits: &[ByteEdit]) -> Option<Range<usize>> {
    if edits
        .iter()
        .any(|edit| edit.replacement.contains("__future__"))
    {
        return None;
    }
    let src = tree.source();
    let min_start = edits.iter().map(|e| e.start).min()?;
    let max_end = edits.iter().map(|e| e.end).max()?;
    for child in tree.children() {
        let r = child.range();
        if r.start <= min_start && max_end <= r.end {
            if child.kind() == SynKind::FutureImportStatement {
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
    let after = apply_byte_edits(&src[stmt_range.clone()], &shifted);
    if xpd_python::parses_python_cells(&after) {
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
    tree: PyNode<'_>,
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
            for layer in partition_non_overlapping(stmt_candidates) {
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
    let view = SyntaxView::parse(src);
    let tree = view.root(src);
    let mut default_candidates = Vec::new();
    let mut import_candidates = Vec::new();
    for (slot, &(_, check)) in checks.iter().enumerate() {
        let line = check
            .diagnostic
            .places
            .first()
            .and_then(|(_, line)| *line)
            .unwrap_or(1);
        let Some(symbol) = check.diagnostic.symbol.as_deref() else {
            continue;
        };
        let edits = match check.rule_name {
            "default-argument" => default_args::fix_default_argument(tree, line, symbol),
            "bypassed-package-facade" => fixes::fix_facade_import(tree, line, symbol),
            _ => None,
        };
        let Some(edits) = edits.map(byte_edits) else {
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
    if !xpd_python::parses_python_cells(src) {
        return results;
    }
    validate_default_edit_group(tree, default_candidates, &mut results);
    if !import_candidates.is_empty() {
        let before_repeats = repeated_imports(tree);
        validate_file_edit_group(src, Some(before_repeats), import_candidates, &mut results);
    }
    results
}

/// The rewrite of an inline copy: the site file and reported line, the file that defines the
/// function to call, and its name.
type CallFix = fn((&Path, PyNode<'_>), usize, (&Path, PyNode<'_>), &str) -> Option<Vec<TextEdit>>;

fn call_fix(
    fix: CallFix,
    (site, src): (&Path, &str),
    line: usize,
    (helper, helper_src): (&Path, &str),
    name: &str,
) -> Option<Vec<ByteEdit>> {
    fix(
        (site, SyntaxView::parse(src).root(src)),
        line,
        (helper, SyntaxView::parse(helper_src).root(helper_src)),
        name,
    )
    .map(byte_edits)
}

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
    call_fix(
        fix,
        (&site_abs, site_src),
        *line,
        (&helper_abs, helper_src),
        name,
    )
    .is_some_and(|edits| edits_accepted(site_src, &edits))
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

/// All top-level imports of a module, every name imported from it, and attribute reads per file.
#[derive(Default)]
struct SingleUseModuleIndex {
    importers: HashMap<String, Vec<usize>>,
    imported_names: HashMap<String, Vec<(usize, String)>>,
    module_importers: HashMap<String, Vec<usize>>,
    attr_reads: HashMap<usize, HashSet<String>>,
}

impl SingleUseModuleIndex {
    fn add(&mut self, root: &Path, path: &Path, idx: usize, tree: PyNode<'_>) {
        let mut attrs = HashSet::new();
        for node in tree.dfs() {
            match node.kind() {
                SynKind::Attribute => {
                    if let Some(attr) = node.field(SynField::Attribute) {
                        attrs.insert(attr.text().to_owned());
                    }
                }
                SynKind::ImportStatement => {
                    for item in node.field_children(SynField::Name) {
                        let dotted = item.field(SynField::Name).unwrap_or(item).text();
                        self.module_importers
                            .entry(dotted.to_owned())
                            .or_default()
                            .push(idx);
                    }
                }
                SynKind::ImportFromStatement => {
                    let Some(target) = node
                        .field(SynField::ModuleName)
                        .and_then(|module| resolve_import_from_dotted(root, path, module.text()))
                    else {
                        continue;
                    };
                    if node.parent() == Some(tree) {
                        self.importers.entry(target.clone()).or_default().push(idx);
                    }
                    let names = self.imported_names.entry(target.clone()).or_default();
                    for name in node.field_children(SynField::Name) {
                        let orig = name.field(SynField::Name).unwrap_or(name).text();
                        names.push((idx, orig.to_owned()));
                        self.module_importers
                            .entry(format!("{target}.{orig}"))
                            .or_default()
                            .push(idx);
                    }
                    if node
                        .children()
                        .any(|child| child.kind() == SynKind::WildcardImport)
                    {
                        names.push((idx, "*".to_owned()));
                    }
                }
                _ => {}
            }
        }
        if !attrs.is_empty() {
            self.attr_reads.insert(idx, attrs);
        }
    }

    fn alias_used_externally(&self, caller: &str, caller_idx: usize, alias: &str) -> bool {
        if self.imported_names.get(caller).is_some_and(|names| {
            names
                .iter()
                .any(|(idx, name)| *idx != caller_idx && (name == alias || name == "*"))
        }) {
            return true;
        }
        let mut candidate_modules = vec![caller];
        let mut prefix = caller;
        while let Some((parent, _)) = prefix.rsplit_once('.') {
            candidate_modules.push(parent);
            prefix = parent;
        }
        candidate_modules.into_iter().any(|module| {
            self.module_importers.get(module).is_some_and(|importers| {
                importers.iter().any(|&other_idx| {
                    other_idx != caller_idx
                        && self
                            .attr_reads
                            .get(&other_idx)
                            .is_some_and(|attrs| attrs.contains(alias))
                })
            })
        })
    }

    fn sole_importer(&self, target: &str, helper: usize) -> Option<usize> {
        let mut importers = self
            .importers
            .get(target)?
            .iter()
            .copied()
            .filter(|&idx| idx != helper);
        let caller = importers.next()?;
        importers.next().is_none().then_some(caller)
    }

    fn edits(
        &self,
        root: &Path,
        helper: &str,
        helper_src: &str,
        caller_idx: usize,
        caller_path: &Path,
        caller_src: &str,
    ) -> Option<Vec<ByteEdit>> {
        if is_notebook(caller_path) {
            return None;
        }
        let view = SyntaxView::parse(caller_src);
        let caller_root = view.root(caller_src);
        let import_stmt = caller_root.children().find(|stmt| {
            stmt.kind() == SynKind::ImportFromStatement
                && stmt.field(SynField::ModuleName).is_some_and(|module| {
                    resolve_import_from_dotted(root, caller_path, module.text()).as_deref()
                        == Some(helper)
                })
        })?;
        let caller = module_dotted_path(root, caller_path)?;
        if import_stmt
            .field_children(SynField::Name)
            .filter_map(|item| item.field(SynField::Alias))
            .any(|alias| self.alias_used_externally(&caller, caller_idx, alias.text()))
        {
            return None;
        }
        let helper_view = SyntaxView::parse(helper_src);
        fixes::inline_single_use_module_edits(
            caller_root,
            helper_view.root(helper_src),
            import_stmt,
        )
        .map(byte_edits)
    }
}

fn can_plan_single_use_module_indexed(
    index: &SingleUseModuleIndex,
    root: &Path,
    paths: &[PathBuf],
    sources: &[Option<String>],
    helper_idx: usize,
) -> Option<bool> {
    let helper = module_dotted_path(root, &paths[helper_idx])?;
    let caller = index.sole_importer(&helper, helper_idx)?;
    let src = sources[caller].as_deref()?;
    let edits = index.edits(
        root,
        &helper,
        sources[helper_idx].as_deref()?,
        caller,
        &paths[caller],
        src,
    )?;
    Some(edits_accepted(src, &edits))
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
pub fn evaluate_feasibility_batch(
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
        if is_python_codemod(check.rule_name) && !check.is_python {
            results[idx] = false;
            continue;
        }
        let call_fix: Option<CallFix> = match check.rule_name {
            "inline-project-helper" => Some(fixes::fix_inline_project_helper),
            "inline-exported-expression" => Some(fixes::fix_inline_exported_expression),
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
        let local_outcomes: Vec<Vec<(usize, bool)>> = groups
            .par_iter()
            .with_max_len(1)
            .map(|(file_idx, group)| {
                let Some(src) = sources[*file_idx].as_deref() else {
                    return group.iter().map(|(idx, _)| (*idx, false)).collect();
                };
                evaluate_file_local_checks(src, group)
            })
            .collect();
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
            let tree = SyntaxView::parse(def_src);
            let ok = fixes::fix_single_use_wrapper(
                tree.root(def_src),
                def_line,
                caller_line.unwrap_or(1),
                wrapper_name,
            )
            .map(byte_edits)
            .is_some_and(|edits| edits_accepted(def_src, &edits));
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
    let mut index = SingleUseModuleIndex::default();
    for (idx, src) in sources.iter().enumerate() {
        if let Some(src) = src.as_deref().filter(|src| src.contains("import")) {
            index.add(
                abs_root,
                &abs_paths[idx],
                idx,
                SyntaxView::parse(src).root(src),
            );
        }
    }
    let module_outcomes: Vec<_> = module_checks
        .into_par_iter()
        .map(|(idx, check)| {
            (
                idx,
                can_plan_single_use_module_indexed(
                    &index,
                    abs_root,
                    abs_paths,
                    sources,
                    check.primary_idx,
                )
                .unwrap_or(false),
            )
        })
        .collect();
    for (idx, ok) in module_outcomes {
        results[idx] = ok;
    }
}

fn can_plan_import_cycle(candidates: &[(&str, Option<usize>)]) -> bool {
    candidates.iter().any(|(src, line)| {
        fixes::fix_type_checking_import_cycle(SyntaxView::parse(src).root(src), *line)
            .is_some_and(|edits| edits_accepted(src, &byte_edits(edits)))
    })
}

fn collect_exclusive_candidate_files(
    root: &Path,
    issues: &[PlanIssue<'_>],
    allowed: Applicability,
) -> BTreeSet<PathBuf> {
    let mut exclusive = BTreeSet::new();
    if allowed < Applicability::Unsafe {
        return exclusive;
    }
    for issue in issues {
        if issue.package != "untangle"
            || !matches!(
                issue.rule_name,
                "import-cycle" | "single-use-wrapper" | "single-use-module"
            )
        {
            continue;
        }
        let abs =
            std::fs::canonicalize(root.join(issue.file)).unwrap_or_else(|_| root.join(issue.file));
        exclusive.insert(abs);
        for (file, _) in &issue.related {
            let rel_abs =
                std::fs::canonicalize(root.join(file)).unwrap_or_else(|_| root.join(file));
            exclusive.insert(rel_abs);
        }
    }
    exclusive
}

struct SequentialPlanState<'a> {
    root: &'a Path,
    sources: &'a Sources,
    selected: &'a BTreeSet<PathBuf>,
    allowed: Applicability,
    exclusive_files: BTreeSet<PathBuf>,
    batched_edits: BTreeMap<PathBuf, Vec<(String, ByteEdit)>>,
    before_checks: BTreeMap<PathBuf, BeforeSyntax>,
    out: Vec<PlannedUntangle>,
}

impl SequentialPlanState<'_> {
    fn before_syntax(&mut self, abs: &Path, tree: PyNode<'_>) -> BeforeSyntax {
        *self
            .before_checks
            .entry(abs.to_path_buf())
            .or_insert_with(|| BeforeSyntax {
                parses: xpd_python::parses_python_cells(tree.source()),
                repeats: repeated_imports(tree),
            })
    }

    fn process_issue(&mut self, abs: &Path, issue: &PlanIssue<'_>) {
        if self.exclusive_files.contains(abs) {
            return;
        }
        let Some(tree) = self.sources.get(abs) else {
            return;
        };
        let line = issue.line.unwrap_or(1);
        let rule_id = issue.rule_id.as_str();
        let node = tree.root();
        match issue.rule_name {
            "default-argument" => {
                if let Some(kw_name) = issue.symbol
                    && let Some(edits) =
                        default_args::fix_default_argument(node, line, kw_name).map(byte_edits)
                {
                    let before = self.before_syntax(abs, node);
                    if edits_accepted_with_before(
                        tree.source(),
                        before,
                        &edits,
                        ImportRepeatCheck::Skip,
                    ) {
                        push_non_overlapping(&mut self.batched_edits, abs, rule_id, edits);
                    }
                }
            }
            "bypassed-package-facade" if self.allowed >= Applicability::Unsafe => {
                if let Some(facade) = issue.symbol
                    && let Some(edits) =
                        fixes::fix_facade_import(node, line, facade).map(byte_edits)
                {
                    let before = self.before_syntax(abs, node);
                    if edits_accepted_with_before(
                        tree.source(),
                        before,
                        &edits,
                        ImportRepeatCheck::Verify,
                    ) {
                        push_non_overlapping(&mut self.batched_edits, abs, rule_id, edits);
                    }
                }
            }
            name @ ("inline-project-helper" | "inline-exported-expression")
                if self.allowed >= Applicability::Unsafe =>
            {
                let fix: CallFix = if name == "inline-project-helper" {
                    fixes::fix_inline_project_helper
                } else {
                    fixes::fix_inline_exported_expression
                };
                let helper_abs = issue
                    .related
                    .first()
                    .filter(|(_, line)| line.is_none())
                    .map(|(file, _)| {
                        std::fs::canonicalize(self.root.join(file))
                            .unwrap_or_else(|_| self.root.join(file))
                    });
                if let Some(helper_abs) = helper_abs
                    && let Some(helper_tree) = self.sources.get(&helper_abs)
                    && let Some(name) = issue.symbol
                    && let Some(mut edits) =
                        fix((abs, node), line, (&helper_abs, helper_tree.root()), name)
                            .map(byte_edits)
                {
                    let before = self.before_syntax(abs, node);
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
                        &edits,
                        ImportRepeatCheck::Verify,
                    ) {
                        push_non_overlapping(&mut self.batched_edits, abs, rule_id, edits);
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
                if let Some(planned) =
                    plan_import_cycle_mutation(&ctx, issue, abs, rule_id, &mut self.exclusive_files)
                {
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
                    rule_id,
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
                    rule_id,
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
pub fn plan_untangle_mutations(
    root: &Path,
    sources: &Sources,
    selected: &BTreeSet<PathBuf>,
    issues: &[PlanIssue<'_>],
    allowed: Applicability,
) -> Vec<PlannedUntangle> {
    let has_exclusive_candidate = collect_exclusive_candidate_files(root, issues, allowed);
    let mut fast_batch_by_file: BTreeMap<PathBuf, Vec<&PlanIssue<'_>>> = BTreeMap::new();
    let mut remaining_issues: Vec<(PathBuf, &PlanIssue<'_>)> = Vec::new();
    for issue in issues {
        if issue.package != "untangle" {
            continue;
        }
        let abs =
            std::fs::canonicalize(root.join(issue.file)).unwrap_or_else(|_| root.join(issue.file));
        if (!selected.is_empty() && !selected.contains(&abs)) || !sources.contains_key(&abs) {
            continue;
        }
        let is_local_batch = issue.rule_name == "default-argument"
            || (issue.rule_name == "bypassed-package-facade" && allowed >= Applicability::Unsafe);
        if is_local_batch && !has_exclusive_candidate.contains(&abs) {
            fast_batch_by_file.entry(abs).or_default().push(issue);
        } else {
            remaining_issues.push((abs, issue));
        }
    }
    let fast_files: Vec<(PathBuf, Vec<&PlanIssue<'_>>)> = fast_batch_by_file.into_iter().collect();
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
    tree: &ParsedPythonFile,
    file_issues: &[&PlanIssue<'_>],
) -> Option<PlannedUntangle> {
    let mut candidate_items: Vec<(String, Vec<ByteEdit>, ImportRepeatCheck)> = Vec::new();
    let node = tree.root();
    for issue in file_issues {
        let line = issue.line.unwrap_or(1);
        let rule_id = issue.rule_id.clone();
        let (edits, check_imports) = match issue.rule_name {
            "default-argument" => {
                let Some(kw_name) = issue.symbol else {
                    continue;
                };
                let Some(edits) =
                    default_args::fix_default_argument(node, line, kw_name).map(byte_edits)
                else {
                    continue;
                };
                (edits, ImportRepeatCheck::Skip)
            }
            "bypassed-package-facade" => {
                let Some(facade) = issue.symbol else {
                    continue;
                };
                let Some(edits) = fixes::fix_facade_import(node, line, facade).map(byte_edits)
                else {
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
    if !xpd_python::parses_python_cells(src) {
        return None;
    }
    let has_facade = candidate_items
        .iter()
        .any(|(_, _, check)| *check == ImportRepeatCheck::Verify);
    let before = BeforeSyntax {
        parses: true,
        repeats: if has_facade {
            repeated_imports(node)
        } else {
            0
        },
    };
    let mut combined: Vec<(String, ByteEdit)> = Vec::new();
    for (rule_id, edits, _) in &candidate_items {
        let overlaps = edits.iter().any(|cand| {
            combined
                .iter()
                .any(|(_, existing)| edit_overlaps(cand, existing))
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
    let next = apply_byte_edits(src, &all_edits);
    if next != src && xpd_python::parses_python_cells(&next) {
        if !has_facade || repeated_imports_in_source(&next) <= before.repeats {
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
                    source: next,
                }],
            });
        }
    }
    let mut fallback_batched: BTreeMap<PathBuf, Vec<(String, ByteEdit)>> = BTreeMap::new();
    for (rule_id, edits, check_imports) in candidate_items {
        if edits_accepted_with_before(src, before, &edits, check_imports) {
            push_non_overlapping(&mut fallback_batched, abs, &rule_id, edits);
        }
    }
    let mut fallback_out = Vec::new();
    flush_batched_edits(fallback_batched, &mut fallback_out);
    fallback_out.into_iter().next()
}

struct UntanglePlanCtx<'a> {
    root: &'a Path,
    sources: &'a Sources,
    selected: &'a BTreeSet<PathBuf>,
    batched_edits: &'a BTreeMap<PathBuf, Vec<(String, ByteEdit)>>,
}

fn plan_import_cycle_mutation(
    ctx: &UntanglePlanCtx<'_>,
    issue: &PlanIssue<'_>,
    abs: &Path,
    rule_id: &str,
    exclusive_files: &mut BTreeSet<PathBuf>,
) -> Option<PlannedUntangle> {
    let mut candidates = vec![(abs.to_path_buf(), issue.line)];
    for &(file, line) in &issue.related {
        let rel_abs =
            std::fs::canonicalize(ctx.root.join(file)).unwrap_or_else(|_| ctx.root.join(file));
        candidates.push((rel_abs, line));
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
        if let Some(edits) =
            fixes::fix_type_checking_import_cycle(cand_tree.root(), cand_line).map(byte_edits)
            && edits_accepted(cand_tree.source(), &edits)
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
    issue: &PlanIssue<'_>,
    abs: &Path,
    tree: &ParsedPythonFile,
    rule_id: &str,
    exclusive_files: &mut BTreeSet<PathBuf>,
) -> Option<PlannedUntangle> {
    let wrapper_name = issue.symbol?;
    let def_line = issue.line.unwrap_or(1);
    let &(caller, caller_line) = issue.related.first()?;
    let caller_abs =
        std::fs::canonicalize(ctx.root.join(caller)).unwrap_or_else(|_| ctx.root.join(caller));
    if caller_abs != abs {
        return None;
    }
    let caller_line = caller_line.unwrap_or(1);
    let mentioned_elsewhere = ctx
        .sources
        .iter()
        .any(|(path, other)| path != abs && other.source().contains(wrapper_name));
    if mentioned_elsewhere {
        return None;
    }
    let edits = byte_edits(fixes::fix_single_use_wrapper(
        tree.root(),
        def_line,
        caller_line,
        wrapper_name,
    )?);
    if !edits_accepted(tree.source(), &edits) {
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
    sources: &Sources,
    abs: &Path,
    tree: &ParsedPythonFile,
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
            .is_some_and(|before| edits_accepted(before.source(), edits)),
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
            .any(|(_, existing)| edit_overlaps(cand, existing))
    });
    if !overlaps {
        for edit in edits {
            entry.push((rule_id.to_owned(), edit));
        }
    }
}

/// The edits that delete the top-level definition reported at `line`.
pub fn fix_unreferenced_def(src: &str, line: usize) -> Option<Vec<ByteEdit>> {
    fixes::fix_unreferenced_def(SyntaxView::parse(src).root(src), line).map(byte_edits)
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

fn fix_single_use_module(
    root: &Path,
    sources: &Sources,
    helper_path: &Path,
    helper_tree: &ParsedPythonFile,
    touched: &BTreeSet<PathBuf>,
) -> Option<Vec<UntangleMutation>> {
    let helper_dotted = module_dotted_path(root, helper_path)?;
    let mut index = SingleUseModuleIndex::default();
    let mut helper_idx = None;
    for (idx, (path, tree)) in sources.iter().enumerate() {
        if path == helper_path {
            helper_idx = Some(idx);
        }
        let src = tree.source();
        if src.contains("import") {
            index.add(root, path, idx, tree.root());
        }
    }
    let caller = index.sole_importer(&helper_dotted, helper_idx?)?;
    let (caller_path, caller_tree) = sources.iter().nth(caller)?;
    if touched.contains(caller_path) {
        return None;
    }
    let edits = index.edits(
        root,
        &helper_dotted,
        helper_tree.source(),
        caller,
        caller_path,
        caller_tree.source(),
    )?;
    Some(vec![
        UntangleMutation::Edit {
            path: caller_path.clone(),
            edits,
        },
        UntangleMutation::DeleteFile {
            path: helper_path.to_path_buf(),
        },
    ])
}
