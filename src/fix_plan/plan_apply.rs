//! Deterministic execution engine for answered [`FixPlanSpec`] items with rollback journaling.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

use super::move_module::{apply_move_plan, plan_move_module};
use super::plan::{
    AnswerBundle, FixPlanSpec, PlanAnswer, PlanBundle, PlanItem, SchemaTargetMode,
    enclosing_refactor_target, node_at_range, resolve_replace_target, sha256_hex,
    top_level_statement,
};
use super::plan_ops::{
    apply_add_newtypes, apply_cast_binary, apply_chain_method, apply_enum_dtype,
    apply_extract_lookup, apply_inject_binding_arg, apply_insert_stmt_before, apply_prepend_prefix,
    apply_rename_symbol, apply_replace_call_args, apply_rewrite_call_target,
    apply_route_sample_weight, apply_scale_comparison,
};
use crate::codemod::files::{
    ByteEdit, FileEdit, FileMutation, apply_byte_edits, checked_mutations, validate_python_syntax,
};
use crate::rewrite::algebra::replacements;
use crate::rewrite::call_edit::{
    insert_kwarg_allowing_splat, insert_positional_arg, replace_kwarg_value, target_call,
};
use crate::source::File;
use crate::syntax::{self, Node, Root};
use crate::text_edit::Replacement;
use crate::workspace::Workspace;
use xpd_fix::rewrite::{RngChoice, RngSource};
use xpd_fix::{Consent, FixError, SafeDeletion};
use xpd_python::SyntaxView;

/// Result summary emitted by `xpd check --apply-plan`.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct ApplyPlanReport {
    pub(crate) applied: usize,
    pub(crate) files_changed: usize,
    pub(crate) moved: Vec<(String, String)>,
}

/// Applies the answered plans of `planned` atomically with `file_sha256`, syntax, and `Journal` protection.
pub(crate) fn apply_answers(
    root: &Path,
    workspace: &Workspace,
    planned: &PlanBundle,
    bundle: &AnswerBundle,
) -> Result<ApplyPlanReport> {
    let by_id: BTreeMap<&str, &PlanItem> = planned
        .plans
        .iter()
        .map(|p| (p.plan_id.as_str(), p))
        .collect();
    let spec_lookup = build_spec_lookup(workspace);
    let scan_cache = crate::scan::ScanCache::new(&workspace.catalog).in_project(root);
    let mut spec_resolver = PlanSpecResolver {
        per_file_specs: BTreeMap::new(),
        scan_cache: &scan_cache,
        settings: &workspace.settings,
        spec_lookup: &spec_lookup,
    };

    let mut batch = PythonEdits::default();
    let mut manifest_updates: BTreeMap<PathBuf, String> = BTreeMap::new();
    let mut pending_deletes: BTreeSet<PathBuf> = BTreeSet::new();
    let mut applied = 0usize;

    for answer in &bundle.answers {
        let item = by_id
            .get(answer.plan_id.as_str())
            .with_context(|| format!("unknown or stale plan_id `{}`", answer.plan_id))?;
        let (disk, source) = load_verified_source(root, item, answer, &mut batch.originals)?;
        if item.kind == "remove-project-dependency" {
            let current = manifest_updates
                .get(&disk)
                .map_or(source.as_str(), String::as_str);
            let updated = apply_remove_project_dependency(current, answer).with_context(|| {
                format!("failed executing plan `{}` ({})", item.plan_id, item.rule)
            })?;
            manifest_updates.insert(disk, updated);
            applied += 1;
            continue;
        }
        if item.kind == "add-project-dependency" {
            let current = manifest_updates
                .get(&disk)
                .map_or(source.as_str(), String::as_str);
            let updated = apply_add_project_dependency(current, answer).with_context(|| {
                format!("failed executing plan `{}` ({})", item.plan_id, item.rule)
            })?;
            manifest_updates.insert(disk, updated);
            applied += 1;
            continue;
        }
        if matches!(
            item.kind,
            "delete-orphaned-module" | "delete-unreferenced-def"
        ) {
            apply_deletion_answer(
                item,
                answer,
                disk,
                &source,
                &mut pending_deletes,
                &mut batch.single_file_edits,
            )?;
            applied += 1;
            continue;
        }
        plan_python_answer(
            &mut batch,
            root,
            &mut spec_resolver,
            item,
            answer,
            disk,
            &source,
        )?;
        applied += 1;
    }

    let mut files_changed = write_single_file_updates(
        root,
        &batch.originals,
        batch.single_file_edits,
        manifest_updates,
        &pending_deletes,
    )?;
    let (moved_files, moved) = apply_pending_moves(root, batch.pending_moves)?;
    files_changed += moved_files;

    Ok(ApplyPlanReport {
        applied,
        files_changed,
        moved,
    })
}

#[derive(Default)]
struct PythonEdits {
    pending_moves: Vec<(PathBuf, PathBuf)>,
    rename_targets: BTreeSet<String>,
    originals: BTreeMap<PathBuf, String>,
    single_file_edits: BTreeMap<PathBuf, Vec<ByteEdit>>,
}

fn plan_python_answer(
    batch: &mut PythonEdits,
    root: &Path,
    spec_resolver: &mut PlanSpecResolver<'_>,
    item: &PlanItem,
    answer: &PlanAnswer,
    disk: PathBuf,
    source: &str,
) -> Result<()> {
    let tree = syntax::parse(source);
    let node = node_at_range(&tree, &item.range).with_context(|| {
        format!(
            "plan `{}` no longer matches AST range {:?} in {}",
            item.plan_id,
            item.range,
            item.file.display()
        )
    })?;
    if item.rule == "untangle/private-import-reexport" {
        let edits = apply_reexport_import_plan(item, &node, answer)
            .with_context(|| format!("failed executing plan `{}` ({})", item.plan_id, item.rule))?;
        batch
            .single_file_edits
            .entry(disk)
            .or_default()
            .extend(edits);
        return Ok(());
    }
    let spec = spec_resolver.resolve(&disk, item, source, &tree)?;
    if matches!(spec, FixPlanSpec::RenameModule) {
        let target_rel = required_str(answer, "new_path")?;
        let target_abs = root.join(target_rel);
        batch.pending_moves.push((disk, target_abs));
        return Ok(());
    }
    if matches!(spec, FixPlanSpec::RenameSymbol)
        && let Some(definition) = workspace_definition(&node)
    {
        let new_name = required_str(answer, "new_name")?.trim();
        ensure!(
            batch.rename_targets.insert(new_name.to_owned()),
            "duplicate workspace rename target `{new_name}`"
        );
        let ws_edits = crate::codemod::symbol_rename::plan_workspace_rename_symbol(
            root,
            &disk,
            &definition,
            new_name,
        )
        .with_context(|| format!("failed executing plan `{}` ({})", item.plan_id, item.rule))?;
        merge_rename_edits(ws_edits, &mut batch.originals, &mut batch.single_file_edits)?;
        return Ok(());
    }
    let edits = execute_single_file_plan(&spec, &tree, source, &node, answer)
        .and_then(|edits| checked_answer(edits, &disk, &tree, item, answer))
        .with_context(|| format!("failed executing plan `{}` ({})", item.plan_id, item.rule))?;
    let entry = batch.single_file_edits.entry(disk).or_default();
    entry.extend(edits);
    Ok(())
}

/// The edits that `answer` makes, which delete code only when it confirms that. An import that
/// the file has already needs no confirmation.
fn checked_answer(
    replacements: Vec<Replacement>,
    path: &Path,
    tree: &Root,
    item: &PlanItem,
    answer: &PlanAnswer,
) -> Result<Vec<ByteEdit>> {
    let edits: Vec<ByteEdit> = (replacements.into_iter())
        .map(|replacement| ByteEdit {
            start: replacement.range.start,
            end: replacement.range.end,
            replacement: replacement.text,
        })
        .collect();
    let confirm = item.confirm(answer);
    let consent = if let Some(confirm) = &confirm {
        Consent::Confirmed(confirm)
    } else if answer
        .text("replacement")
        .is_ok_and(|text| import_already_present(tree, text))
    {
        Consent::Safe(SafeDeletion::RepeatedImport)
    } else {
        Consent::None
    };
    match checked_mutations(&[FileMutation::Edit(path, tree.source(), &edits)], consent) {
        Ok(_) | Err(FixError::Empty) => Ok(edits),
        Err(error) => Err(error.into()),
    }
}

fn workspace_definition<'a>(node: &Node<'a>) -> Option<Node<'a>> {
    let definition = if node.kind() == "identifier" {
        node.parent().filter(|parent| {
            parent
                .field("name")
                .is_some_and(|name| name.range() == node.range())
        })
    } else {
        Some(node.clone())
    }?;
    let is_top_level = definition.parent().is_some_and(|p| {
        p.kind() == "module"
            || (p.kind() == "decorated_definition"
                && p.parent().is_some_and(|gp| gp.kind() == "module"))
    });
    (matches!(
        definition.kind().as_ref(),
        "function_definition" | "class_definition"
    ) && is_top_level)
        .then_some(definition)
}

fn merge_rename_edits(
    ws_edits: BTreeMap<PathBuf, Vec<ByteEdit>>,
    originals: &mut BTreeMap<PathBuf, String>,
    single_file_edits: &mut BTreeMap<PathBuf, Vec<ByteEdit>>,
) -> Result<()> {
    for (target_disk, edits) in ws_edits {
        if !originals.contains_key(&target_disk) {
            let text = fs::read_to_string(&target_disk)
                .with_context(|| format!("cannot read {}", target_disk.display()))?;
            originals.insert(target_disk.clone(), text);
        }
        single_file_edits
            .entry(target_disk)
            .or_default()
            .extend(edits);
    }
    Ok(())
}

fn apply_pending_moves(
    root: &Path,
    pending_moves: Vec<(PathBuf, PathBuf)>,
) -> Result<(usize, Vec<(String, String)>)> {
    let mut files_changed = 0usize;
    let mut moved = Vec::new();
    for (from, to) in pending_moves {
        let mut plan = plan_move_module(root, &from, &to)?;
        let touched = plan.updates.len() + 1;
        apply_move_plan(&mut plan)?;
        files_changed += touched;
        let rel_from = from
            .strip_prefix(&plan.root)
            .unwrap_or(&from)
            .to_string_lossy()
            .replace('\\', "/");
        let rel_to = to
            .strip_prefix(&plan.root)
            .unwrap_or(&to)
            .to_string_lossy()
            .replace('\\', "/");
        moved.push((rel_from, rel_to));
    }
    Ok((files_changed, moved))
}

pub(crate) fn apply_deletion_answer(
    item: &PlanItem,
    answer: &PlanAnswer,
    disk: PathBuf,
    source: &str,
    pending_deletes: &mut BTreeSet<PathBuf>,
    single_file_edits: &mut BTreeMap<PathBuf, Vec<ByteEdit>>,
) -> Result<()> {
    let confirm = item.confirm(answer).with_context(|| {
        format!(
            "plan `{}` requires explicit `confirm_delete: true` for {}",
            item.plan_id,
            item.file.display()
        )
    })?;
    let consent = Consent::Confirmed(&confirm);
    if item.kind == "delete-orphaned-module" {
        checked_mutations(&[FileMutation::Delete(&disk)], consent)?;
        pending_deletes.insert(disk);
        return Ok(());
    }
    let tree = syntax::parse(source);
    let edits = crate::codemod::untangle_fixes::fix_unreferenced_def(&tree, item.line)
        .with_context(|| {
            format!(
                "could not locate top-level definition at {}:{}",
                item.file.display(),
                item.line
            )
        })?;
    checked_mutations(&[FileMutation::Edit(&disk, source, &edits)], consent)?;
    single_file_edits.entry(disk).or_default().extend(edits);
    Ok(())
}

fn load_verified_source(
    root: &Path,
    item: &PlanItem,
    answer: &PlanAnswer,
    originals: &mut BTreeMap<PathBuf, String>,
) -> Result<(PathBuf, String)> {
    if let Some(expected_hash) = &answer.file_sha256 {
        ensure!(
            expected_hash == &item.file_sha256,
            "{} changed since --plan was generated; re-run `uvx xpd@latest check --plan`",
            item.file.display()
        );
    }
    let disk = fs::canonicalize(root.join(&item.file))
        .with_context(|| format!("cannot find {}", item.file.display()))?;
    let source = if let Some(src) = originals.get(&disk) {
        src.clone()
    } else {
        let src =
            fs::read_to_string(&disk).with_context(|| format!("cannot read {}", disk.display()))?;
        ensure!(
            sha256_hex(src.as_bytes()) == item.file_sha256,
            "{} changed since --plan was generated; re-run `uvx xpd@latest check --plan`",
            item.file.display()
        );
        originals.insert(disk.clone(), src.clone());
        src
    };
    Ok((disk, source))
}

fn write_single_file_updates(
    root: &Path,
    originals: &BTreeMap<PathBuf, String>,
    single_file_edits: BTreeMap<PathBuf, Vec<ByteEdit>>,
    manifest_updates: BTreeMap<PathBuf, String>,
    pending_deletes: &BTreeSet<PathBuf>,
) -> Result<usize> {
    let mut updated_sources: BTreeMap<PathBuf, String> = BTreeMap::new();
    for (disk, edits) in single_file_edits {
        if pending_deletes.contains(&disk) {
            continue;
        }
        ensure_nonoverlapping(&disk, &edits)?;
        let before = originals
            .get(&disk)
            .context("missing original source for edited file")?;
        let after = apply_byte_edits(before, edits);
        validate_python_syntax(&disk, &after)?;
        if after != *before {
            updated_sources.insert(disk, after);
        }
    }
    for (disk, after) in manifest_updates {
        let before = originals
            .get(&disk)
            .context("missing original source for edited manifest")?;
        let _: toml_edit::DocumentMut = after
            .parse()
            .with_context(|| format!("invalid TOML generated for {}", disk.display()))?;
        if after != *before {
            updated_sources.insert(disk, after);
        }
    }
    if updated_sources.is_empty() && pending_deletes.is_empty() {
        return Ok(0);
    }
    let canonical_root = fs::canonicalize(root).or_else(|_| std::path::absolute(root))?;
    let mut file_edits: Vec<FileEdit<'_>> = updated_sources
        .iter()
        .filter_map(|(path, after)| {
            let before = originals.get(path)?;
            Some(FileEdit {
                path,
                before: Some(before.as_str()),
                after: Some(after.as_str()),
            })
        })
        .collect();
    for path in pending_deletes {
        if let Some(before) = originals.get(path) {
            file_edits.push(FileEdit {
                path,
                before: Some(before.as_str()),
                after: None,
            });
        }
    }
    let count = file_edits.len();
    crate::codemod::files::write_journaled_files(&canonical_root, &file_edits)?;
    Ok(count)
}

/// Applies one single-file plan in memory (used by LSP code actions).
pub(crate) fn apply_plan_in_memory(
    spec: &FixPlanSpec,
    file: File<'_>,
    source: &str,
    item: &PlanItem,
    answer: &PlanAnswer,
) -> Result<String> {
    apply_plan_tracking_target(spec, file, source, item, answer).map(|(after, _)| after)
}

/// Applies one single-file plan in memory and tracks the target byte range across edits.
pub(crate) fn apply_plan_tracking_target(
    spec: &FixPlanSpec,
    file: File<'_>,
    source: &str,
    item: &PlanItem,
    answer: &PlanAnswer,
) -> Result<(String, std::ops::Range<usize>)> {
    let range = &item.range;
    let tree = syntax::parse(source);
    let node = node_at_range(&tree, range)
        .with_context(|| format!("missing AST node at {:?} in {}", range, file.path.display()))?;
    let replacements = execute_single_file_plan(spec, &tree, source, &node, answer)?;
    let edits = checked_answer(replacements, file.path, &tree, item, answer)?;
    let mut target = range.clone();
    for edit in &edits {
        let delta = edit.replacement.len().cast_signed() - (edit.end - edit.start).cast_signed();
        if edit.end <= range.start {
            target.start = target.start.saturating_add_signed(delta);
        }
        if edit.end <= range.end {
            target.end = target.end.saturating_add_signed(delta);
        }
    }
    ensure_nonoverlapping(file.path, &edits)?;
    let after = apply_byte_edits(source, edits);
    validate_python_syntax(file.path, &after)?;
    Ok((after, target))
}

fn build_spec_lookup(workspace: &Workspace) -> BTreeMap<(String, &'static str), FixPlanSpec> {
    let mut map = BTreeMap::new();
    for pack in &workspace.catalog.packs {
        for rule in workspace.catalog.active_rules(pack) {
            if let Some(spec) = &rule.fix_plan {
                map.entry((rule.id.to_string(), spec.kind_name()))
                    .or_insert_with(|| spec.clone());
            } else if pack.module == "optimize" {
                let spec = crate::fix_spec::optimize_refactor_brief(rule.id.name());
                map.entry((rule.id.to_string(), spec.kind_name()))
                    .or_insert(spec);
            }
        }
    }
    map
}

fn find_plan_spec<'a>(
    lookup: &'a BTreeMap<(String, &'static str), FixPlanSpec>,
    rule: &str,
    kind: &'static str,
) -> Option<&'a FixPlanSpec> {
    lookup.get(&(rule.to_owned(), kind))
}

fn execute_single_file_plan(
    spec: &FixPlanSpec,
    tree: &Root,
    source: &str,
    node: &Node<'_>,
    answer: &PlanAnswer,
) -> Result<Vec<Replacement>> {
    match spec {
        FixPlanSpec::InjectCallArg {
            target_kwarg,
            alt_kwarg,
            positional_index,
            replace_existing,
            ..
        } => {
            let mode = if *replace_existing {
                ArgUpdateMode::Upsert
            } else {
                ArgUpdateMode::InsertOnly
            };
            apply_inject_arg_plan(
                source,
                node,
                target_kwarg.as_deref(),
                alt_kwarg.as_deref(),
                *positional_index,
                mode,
                answer,
            )
        }
        FixPlanSpec::ChooseKwargEnum {
            kwarg,
            positional_index,
            choices,
            replace_existing,
            upsert,
        } => {
            let mode = if *replace_existing || *upsert {
                ArgUpdateMode::Upsert
            } else {
                ArgUpdateMode::InsertOnly
            };
            apply_choose_enum_plan(
                source,
                node,
                kwarg,
                *positional_index,
                choices,
                mode,
                answer,
            )
        }
        FixPlanSpec::ReplaceCallArgs {
            slots,
            extra_kwargs,
            delete_kwargs,
            ..
        } => apply_replace_call_args(source, node, slots, extra_kwargs, delete_kwargs, answer),
        FixPlanSpec::InsertStatementBefore { template, .. } => {
            apply_insert_stmt_before(source, node, template, answer)
        }
        FixPlanSpec::InjectBindingArg {
            target_kwarg,
            target_mode,
            ..
        } => apply_inject_binding_arg(source, node, target_kwarg, *target_mode, answer),
        FixPlanSpec::ChainReceiverMethod { mode, method, .. } => {
            apply_chain_method(tree, source, node, *mode, method.as_deref(), answer)
        }
        FixPlanSpec::RenameSymbol => apply_rename_symbol(tree, node, answer),
        FixPlanSpec::ExtractTypedSchema { mode } => {
            apply_extract_schema_plan(tree, source, node, *mode, answer)
        }
        FixPlanSpec::AddNewTypes => apply_add_newtypes(tree, source, node, answer),
        FixPlanSpec::ReplaceKwargEnumDtype => apply_enum_dtype(node, answer),
        FixPlanSpec::CastBinaryOperand => apply_cast_binary(node, answer),
        FixPlanSpec::PrependStringPrefix => apply_prepend_prefix(node, answer),
        FixPlanSpec::ExtractLookupTable => apply_extract_lookup(node, answer),
        FixPlanSpec::ScaleComparisonSide => apply_scale_comparison(node, answer),
        FixPlanSpec::RouteSampleWeight => apply_route_sample_weight(tree, source, node, answer),
        FixPlanSpec::RewriteCallTarget { mode, .. } => {
            apply_rewrite_call_target(tree, source, node, *mode, answer)
        }
        FixPlanSpec::DeferImportSideEffect => apply_defer_plan(source, node, answer),
        FixPlanSpec::MigrateScopeRng => apply_migrate_rng_plan(source, node, answer),
        FixPlanSpec::ReplaceNode {
            choices, target, ..
        } => apply_replace_node_plan(tree, node, choices, *target, answer),
        FixPlanSpec::RefactorBrief { .. } => apply_refactor_brief(node, answer),
        FixPlanSpec::DeleteUnreferencedDef => apply_delete_unreferenced_def(tree, node, answer),
        FixPlanSpec::DeleteOrphanedModule => {
            bail!("delete-orphaned-module executes at workspace level, not single-file level")
        }
        FixPlanSpec::RemoveProjectDependency => {
            bail!("remove-project-dependency edits pyproject.toml, not a Python file")
        }
        FixPlanSpec::RenameModule => {
            bail!("rename-module executes at workspace level, not single-file level")
        }
    }
}

fn apply_refactor_brief(node: &Node<'_>, answer: &PlanAnswer) -> Result<Vec<Replacement>> {
    let replacement = required_str(answer, "replacement")?;
    let target = enclosing_refactor_target(node).unwrap_or_else(|| node.clone());
    Ok(vec![Replacement {
        range: target.range(),
        text: replacement.to_owned(),
    }])
}

fn apply_delete_unreferenced_def(
    tree: &Root,
    node: &Node<'_>,
    answer: &PlanAnswer,
) -> Result<Vec<Replacement>> {
    ensure!(
        answer.params.get("confirm_delete").and_then(Value::as_bool) == Some(true),
        "delete-unreferenced-def requires explicit confirm_delete: true"
    );
    let line = node.start_pos().line() + 1;
    let edits = crate::codemod::untangle_fixes::fix_unreferenced_def(tree, line)
        .context("could not locate top-level definition to delete")?;
    Ok(edits
        .into_iter()
        .map(|e| Replacement {
            range: e.start..e.end,
            text: e.replacement,
        })
        .collect())
}

struct PlanSpecResolver<'a> {
    per_file_specs: BTreeMap<PathBuf, BTreeMap<(String, usize, usize), FixPlanSpec>>,
    scan_cache: &'a crate::scan::ScanCache<'a>,
    settings: &'a crate::settings::Settings,
    spec_lookup: &'a BTreeMap<(String, &'static str), FixPlanSpec>,
}

impl PlanSpecResolver<'_> {
    fn resolve(
        &mut self,
        disk: &Path,
        item: &PlanItem,
        source: &str,
        tree: &Root,
    ) -> Result<FixPlanSpec> {
        let file_specs = self
            .per_file_specs
            .entry(disk.to_path_buf())
            .or_insert_with(|| {
                let file_ctx = File::on_disk(&item.file);
                let linted = self.scan_cache.report_parsed(
                    file_ctx,
                    source,
                    tree,
                    self.settings,
                    crate::scan::ReportMode::Full,
                );
                linted
                    .found
                    .into_iter()
                    .filter_map(|f| {
                        let key = (f.id().to_string(), f.range.start, f.range.end);
                        Some((key, f.fix_plan?))
                    })
                    .collect()
            });
        file_specs
            .get(&(item.rule.clone(), item.range.start, item.range.end))
            .or_else(|| find_plan_spec(self.spec_lookup, &item.rule, item.kind))
            .cloned()
            .or_else(|| {
                (item.kind == "refactor-brief").then(|| FixPlanSpec::RefactorBrief {
                    contract: item.message.clone(),
                    verify: None,
                })
            })
            .with_context(|| {
                format!(
                    "rule `{}` has no fixPlan specification of kind `{}`",
                    item.rule, item.kind
                )
            })
    }
}

/// Edits for an answered `untangle/private-import-reexport` plan: the chosen proven public import
/// replaces the private one and keeps the caller's local name, so no other code changes.
pub(crate) fn apply_reexport_import_plan(
    item: &PlanItem,
    node: &Node<'_>,
    answer: &PlanAnswer,
) -> Result<Vec<ByteEdit>> {
    let replacement = required_str(answer, "replacement")?.trim();
    let proven = item
        .holes
        .iter()
        .find(|h| h.name == "replacement")
        .is_some_and(|h| h.choices.iter().any(|c| c == replacement));
    ensure!(
        proven,
        "replacement `{replacement}` is not one of the proven public re-exports"
    );
    ensure!(
        node.kind() == "import_from_statement",
        "expected a from import"
    );
    Ok(vec![ByteEdit {
        start: node.range().start,
        end: node.range().end,
        replacement: replacement.to_owned(),
    }])
}

fn apply_replace_node_plan(
    tree: &Root,
    node: &Node<'_>,
    choices: &[String],
    target: super::plan::ReplaceTarget,
    answer: &PlanAnswer,
) -> Result<Vec<Replacement>> {
    let replacement = required_str(answer, "replacement")?.trim();
    if !choices.is_empty() {
        ensure!(
            choices.iter().any(|c| c == replacement),
            "replacement `{replacement}` is not among allowed choices {choices:?}"
        );
    }
    let target_node = resolve_replace_target(node, target)
        .context("matched node has no enclosing target for replace-node")?;
    let text = if matches!(
        target_node.kind().as_ref(),
        "import_statement" | "import_from_statement"
    ) && import_already_present(tree, replacement)
    {
        "pass".to_owned()
    } else {
        replacement.to_owned()
    };
    Ok(vec![Replacement {
        range: target_node.range(),
        text,
    }])
}

fn import_already_present(tree: &Root, replacement: &str) -> bool {
    let trimmed = replacement.trim();
    if let Some(rest) = trimmed.strip_prefix("from ")
        && let Some((module, names)) = rest.split_once(" import ")
    {
        let module = module.trim();
        let wanted: Vec<&str> = names
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        return !wanted.is_empty()
            && wanted.iter().any(|sym| {
                tree.root().dfs().any(|n| {
                    n.kind() == "import_from_statement"
                        && n.field("module_name").is_some_and(|m| m.text() == module)
                        && n.field_children("name").any(|item| item.text() == *sym)
                })
            });
    }
    if let Some(mod_name) = trimmed.strip_prefix("import ") {
        let mod_name = mod_name.trim();
        return tree.root().dfs().any(|n| {
            n.kind() == "import_statement"
                && n.field_children("name").any(|item| item.text() == mod_name)
        });
    }
    false
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArgUpdateMode {
    InsertOnly,
    Upsert,
}

fn apply_inject_arg_plan(
    source: &str,
    node: &Node<'_>,
    target_kwarg: Option<&str>,
    alt_kwarg: Option<&str>,
    positional_index: Option<usize>,
    mode: ArgUpdateMode,
    answer: &PlanAnswer,
) -> Result<Vec<Replacement>> {
    let expr = required_str(answer, "expr")?.trim();
    validate_python_expr(expr)?;
    let call = target_call(node).context("matched node is not inside a call")?;
    let edit = if mode == ArgUpdateMode::Upsert {
        replace_or_insert_arg(
            &call,
            source,
            target_kwarg,
            alt_kwarg,
            positional_index,
            expr,
        )
        .with_context(|| format!("cannot upsert argument `{expr}`"))?
    } else if let Some(kw) = target_kwarg {
        insert_kwarg_allowing_splat(&call, source, kw, expr)
            .with_context(|| format!("cannot insert keyword `{kw}={expr}`"))?
    } else {
        insert_positional_arg(&call, source, positional_index.unwrap_or(0), expr)
            .with_context(|| format!("cannot insert positional argument `{expr}`"))?
    };
    Ok(vec![edit])
}

fn apply_choose_enum_plan(
    source: &str,
    node: &Node<'_>,
    kwarg: &str,
    positional_index: Option<usize>,
    choices: &[String],
    mode: ArgUpdateMode,
    answer: &PlanAnswer,
) -> Result<Vec<Replacement>> {
    let value = required_str(answer, "value")?.trim();
    ensure!(
        choices.iter().any(|c| c == value),
        "value `{value}` is not among allowed choices {choices:?}"
    );
    validate_python_expr(value)?;
    let call = target_call(node).context("matched node is not inside a call")?;
    let edit = if mode == ArgUpdateMode::Upsert {
        replace_or_insert_arg(&call, source, Some(kwarg), None, positional_index, value)
            .with_context(|| format!("cannot set `{kwarg}={value}`"))?
    } else {
        insert_kwarg_allowing_splat(&call, source, kwarg, value)
            .with_context(|| format!("cannot insert `{kwarg}={value}`"))?
    };
    Ok(vec![edit])
}

fn apply_extract_schema_plan(
    tree: &Root,
    source: &str,
    node: &Node<'_>,
    mode: SchemaTargetMode,
    answer: &PlanAnswer,
) -> Result<Vec<Replacement>> {
    let type_name = required_str(answer, "type_name")?.trim();
    validate_identifier(type_name)?;
    let kind = required_str(answer, "kind")?.trim();
    ensure!(
        matches!(kind, "TypedDict" | "NamedTuple"),
        "kind must be TypedDict or NamedTuple, got `{kind}`"
    );
    let fields = parse_fields(answer)?;
    ensure!(!fields.is_empty(), "fields must contain at least one entry");
    build_typed_schema_edits(tree, source, node, type_name, kind, &fields, mode)
}

fn apply_defer_plan(
    source: &str,
    node: &Node<'_>,
    answer: &PlanAnswer,
) -> Result<Vec<Replacement>> {
    let strategy = required_str(answer, "strategy")?.trim();
    let func_name = answer
        .params
        .get("func_name")
        .and_then(Value::as_str)
        .unwrap_or("main")
        .trim();
    validate_identifier(func_name)?;
    build_defer_side_effect_edits(source, node, strategy, func_name)
}

fn apply_migrate_rng_plan(
    source: &str,
    node: &Node<'_>,
    answer: &PlanAnswer,
) -> Result<Vec<Replacement>> {
    let scope_str = required_str(answer, "scope")?.trim();
    let rng_source = match scope_str {
        "local" => RngSource::Local,
        "param" => RngSource::Parameter,
        other => bail!("scope must be `local` or `param`, got `{other}`"),
    };
    let seed = required_str(answer, "seed")?.trim();
    validate_python_expr(seed)?;
    let var_name = answer
        .params
        .get("var_name")
        .and_then(Value::as_str)
        .unwrap_or("rng")
        .trim();
    validate_identifier(var_name)?;
    let choice = RngChoice {
        source: rng_source,
        seed,
        name: var_name,
    };
    let view = SyntaxView::parse(source);
    syntax::same_node(view.root(source), node)
        .and_then(|node| choice.edits(node))
        .map(|edits| replacements(&edits))
        .context("scope contains unsupported legacy random construct")
}

fn replace_or_insert_arg(
    call: &Node<'_>,
    source: &str,
    target_kwarg: Option<&str>,
    alt_kwarg: Option<&str>,
    positional_index: Option<usize>,
    expr: &str,
) -> Option<Replacement> {
    if let Some(kw) = target_kwarg
        && let Some(rep) = replace_kwarg_value(call, kw, expr)
    {
        return Some(rep);
    }
    if let Some(alt) = alt_kwarg
        && let Some(rep) = replace_kwarg_value(call, alt, expr)
    {
        return Some(rep);
    }
    if let Some(idx) = positional_index
        && let Some(args) = call.field("arguments")
    {
        let positional: Vec<Node<'_>> = args
            .named_children()
            .filter(|n| n.kind() != "comment")
            .take_while(|n| {
                !matches!(
                    n.kind().as_ref(),
                    "keyword_argument" | "list_splat" | "dictionary_splat"
                )
            })
            .collect();
        if let Some(arg) = positional.get(idx) {
            return Some(Replacement {
                range: arg.range(),
                text: expr.to_owned(),
            });
        }
    }
    if let Some(kw) = target_kwarg {
        insert_kwarg_allowing_splat(call, source, kw, expr)
    } else {
        insert_positional_arg(call, source, positional_index.unwrap_or(0), expr)
    }
}

fn build_typed_schema_edits(
    tree: &Root,
    source: &str,
    node: &Node<'_>,
    type_name: &str,
    kind: &str,
    fields: &[(String, String)],
    mode: SchemaTargetMode,
) -> Result<Vec<Replacement>> {
    let enclosing_top = top_level_statement(node)
        .context("dict[str, Any] annotation is not inside a module statement")?;
    let mut edits = Vec::new();
    let needs_import = !tree.root().dfs().any(|n| {
        n.kind() == "import_from_statement"
            && n.field("module_name").is_some_and(|m| m.text() == "typing")
            && n.field_children("name").any(|item| item.text() == kind)
    });
    if needs_import {
        let import_pos = find_import_offset(tree, source);
        edits.push(Replacement {
            range: import_pos..import_pos,
            text: format!("from typing import {kind}\n"),
        });
    }
    let mut class_def = format!("class {type_name}({kind}):\n");
    for (fname, ftype) in fields {
        validate_identifier(fname)?;
        validate_python_expr(ftype)?;
        let _ = writeln!(class_def, "    {fname}: {ftype}");
    }
    class_def.push_str("\n\n");
    let insert_at = enclosing_top.range().start;
    edits.push(Replacement {
        range: insert_at..insert_at,
        text: class_def,
    });
    let replacement_expr = if mode == SchemaTargetMode::WrapJsonReturn {
        format!("{type_name}(**{})", node.text())
    } else {
        type_name.to_owned()
    };
    edits.push(Replacement {
        range: node.range(),
        text: replacement_expr,
    });
    if kind == "NamedTuple"
        && let Some(param_node) = node.ancestors().find(|a| {
            matches!(
                a.kind().as_ref(),
                "typed_parameter" | "typed_default_parameter"
            )
        })
        && let Some(param_name) = param_node
            .field("name")
            .or_else(|| {
                param_node
                    .named_children()
                    .find(|c| c.kind() == "identifier")
            })
            .map(|n| n.text().into_owned())
        && let Some(func) = node.ancestors().find(|a| a.kind() == "function_definition")
    {
        let declared: BTreeSet<&str> = fields.iter().map(|(k, _)| k.as_str()).collect();
        for n in func.dfs() {
            if n.kind() == "subscript"
                && n.field("value").is_some_and(|v| v.text() == param_name)
                && let Some(sub) = n.field("subscript")
                && let Some(key) = syntax::python_string_literal(&sub)
                && declared.contains(key.as_str())
                && !n.parent().is_some_and(|p| {
                    p.kind() == "assignment"
                        && p.field("left").is_some_and(|l| l.range() == n.range())
                })
            {
                edits.push(Replacement {
                    range: n.range(),
                    text: format!("{param_name}.{key}"),
                });
            }
        }
    }
    Ok(edits)
}

fn build_defer_side_effect_edits(
    source: &str,
    node: &Node<'_>,
    strategy: &str,
    func_name: &str,
) -> Result<Vec<Replacement>> {
    let stmt = top_level_statement(node).context("side effect is not in a top-level statement")?;
    let stmt_text = &source[stmt.range()];
    let indented = indent_block(stmt_text, "    ");
    let replacement = match strategy {
        "guard_main" => format!("if __name__ == \"__main__\":\n{indented}"),
        "wrap_main" => format!(
            "def {func_name}() -> None:\n{indented}\n\n\nif __name__ == \"__main__\":\n    {func_name}()"
        ),
        "wrap_helper" => format!("def {func_name}() -> None:\n{indented}"),
        other => bail!("strategy must be guard_main, wrap_main, or wrap_helper, got `{other}`"),
    };
    Ok(vec![Replacement {
        range: stmt.range(),
        text: replacement,
    }])
}

fn indent_block(text: &str, prefix: &str) -> String {
    text.lines()
        .map(|line| {
            if line.trim().is_empty() {
                String::new()
            } else {
                format!("{prefix}{line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn find_import_offset(tree: &Root, source: &str) -> usize {
    crate::python_ast::module_import_insertion_offset(tree, source).unwrap_or(0)
}

pub(crate) fn required_str<'a>(answer: &'a PlanAnswer, key: &str) -> Result<&'a str> {
    Ok(answer.text(key)?)
}

fn parse_fields(answer: &PlanAnswer) -> Result<Vec<(String, String)>> {
    let arr = answer
        .params
        .get("fields")
        .and_then(Value::as_array)
        .with_context(|| format!("missing `fields` array for plan `{}`", answer.plan_id))?;
    let mut out = Vec::with_capacity(arr.len());
    for entry in arr {
        let obj = entry.as_object().context("field entry must be an object")?;
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .context("field entry missing string `name`")?;
        let ty = obj.get("type").and_then(Value::as_str).unwrap_or("Any");
        out.push((name.to_owned(), ty.to_owned()));
    }
    Ok(out)
}

pub(crate) fn validate_identifier(name: &str) -> Result<()> {
    ensure!(
        crate::codemod::files::is_valid_python_identifier(name),
        "invalid Python identifier `{name}`"
    );
    Ok(())
}

pub(crate) fn validate_python_expr(expr: &str) -> Result<()> {
    ensure!(
        !expr.is_empty() && xpd_python::parses_python(&format!("_x = ({expr})\n")),
        "invalid Python expression `{expr}`"
    );
    Ok(())
}

fn ensure_nonoverlapping(path: &Path, edits: &[ByteEdit]) -> Result<()> {
    let mut sorted: Vec<(usize, usize)> = edits.iter().map(|e| (e.start, e.end)).collect();
    sorted.sort_unstable();
    for pair in sorted.windows(2) {
        ensure!(
            pair[0].1 <= pair[1].0,
            "overlapping plan edits in {} at {:?} and {:?}",
            path.display(),
            pair[0].0..pair[0].1,
            pair[1].0..pair[1].1
        );
    }
    Ok(())
}

fn normalized_dist_name(spec: &str) -> String {
    crate::venv::normalized(crate::dependency_use::requirement_name(spec))
}

/// Inserts a dependency into `[project].dependencies` or `[dependency-groups].dev` in `pyproject.toml`.
/// Removes every requirement for `package` from `[project].dependencies` and each
/// `[project.optional-dependencies]` extra, dropping an extra that ends up empty.
pub(crate) fn apply_remove_project_dependency(
    toml_src: &str,
    answer: &PlanAnswer,
) -> Result<String> {
    let package = required_str(answer, "package")?.trim();
    ensure!(!package.is_empty(), "empty package name");
    let target = normalized_dist_name(package);
    let mut doc: toml_edit::DocumentMut = toml_src
        .parse()
        .context("cannot parse pyproject.toml as TOML")?;
    let project = doc
        .get_mut("project")
        .and_then(toml_edit::Item::as_table_like_mut)
        .context("pyproject.toml has no [project] table")?;
    let mut removed = 0usize;
    let mut retain = |array: &mut toml_edit::Array| {
        let before = array.len();
        array.retain(|value| {
            value
                .as_str()
                .is_none_or(|spec| normalized_dist_name(spec) != target)
        });
        removed += before - array.len();
    };
    if let Some(deps) = project
        .get_mut("dependencies")
        .and_then(toml_edit::Item::as_array_mut)
    {
        retain(deps);
    }
    if let Some(extras) = project
        .get_mut("optional-dependencies")
        .and_then(toml_edit::Item::as_table_like_mut)
    {
        let mut emptied = Vec::new();
        for (extra, item) in extras.iter_mut() {
            if let Some(deps) = item.as_array_mut() {
                retain(deps);
                if deps.is_empty() {
                    emptied.push(extra.get().to_owned());
                }
            }
        }
        for extra in emptied {
            extras.remove(&extra);
        }
        if extras.is_empty() {
            project.remove("optional-dependencies");
        }
    }
    ensure!(removed > 0, "pyproject.toml does not declare `{package}`");
    let out = doc.to_string();
    let _: toml_edit::DocumentMut = out
        .parse()
        .context("updated pyproject.toml failed TOML validation")?;
    Ok(out)
}

pub(crate) fn apply_add_project_dependency(toml_src: &str, answer: &PlanAnswer) -> Result<String> {
    let package = required_str(answer, "package")?.trim();
    let group = required_str(answer, "group")?.trim();
    ensure!(
        !package.is_empty()
            && !package.contains('\n')
            && !package.contains('\r')
            && package.bytes().all(|b| b.is_ascii_graphic() || b == b' '),
        "invalid package specification `{package}`"
    );
    ensure!(
        matches!(group, "dependencies" | "dev"),
        "unsupported dependency group `{group}`"
    );
    let mut doc: toml_edit::DocumentMut = toml_src
        .parse()
        .context("cannot parse pyproject.toml as TOML")?;
    let (table_name, array_key) = if group == "dev" {
        ("dependency-groups", "dev")
    } else {
        ("project", "dependencies")
    };
    let table_item = doc
        .entry(table_name)
        .or_insert_with(|| toml_edit::Item::Table(toml_edit::Table::new()));
    let table = table_item
        .as_table_mut()
        .with_context(|| format!("[{table_name}] is not a TOML table"))?;
    let array_item = table.entry(array_key).or_insert_with(|| {
        toml_edit::Item::Value(toml_edit::Value::Array(toml_edit::Array::new()))
    });
    let array = array_item
        .as_array_mut()
        .with_context(|| format!("[{table_name}].{array_key} is not a TOML array"))?;
    let target = normalized_dist_name(package);
    let already_present = array
        .iter()
        .filter_map(toml_edit::Value::as_str)
        .any(|existing| normalized_dist_name(existing) == target);
    if !already_present {
        array.push(package);
    }
    let out = doc.to_string();
    let _: toml_edit::DocumentMut = out
        .parse()
        .context("updated pyproject.toml failed TOML validation")?;
    Ok(out)
}
