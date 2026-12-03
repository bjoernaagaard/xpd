//! Deterministic execution engine for answered [`FixPlanSpec`] items with rollback journaling.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::Value;

use super::call_edit::{insert_kwarg, insert_positional_arg, replace_kwarg_value, target_call};
use super::files::{
    ByteEdit, FileEdit, apply_byte_edits, validate_python_syntax, write_python_files,
};
use super::move_module::{SyntaxCheck, apply_move_plan, plan_move_module};
use super::plan::{
    AnswerBundle, FixPlanSpec, PlanAnswer, PlanItem, collect_plans, enclosing_refactor_target,
    node_at_range, sha256_hex, top_level_statement,
};
use super::rng_migrate::{RngScopeMode, migrate_scope_rng_with_params};
use crate::catalog::Filters;
use crate::scan::Replacement;
use crate::source::File;
use crate::syntax::{self, Node, Root};
use crate::workspace::Workspace;

/// Result summary emitted by `xpd fix --apply-plan`.
#[derive(Debug, Serialize)]
pub(crate) struct ApplyPlanReport {
    pub(crate) applied: usize,
    pub(crate) files_changed: usize,
    pub(crate) moved: Vec<(String, String)>,
}

/// Applies all answered plans atomically with `file_sha256`, `libcst`, and `Journal` protection.
pub(crate) fn apply_answers(
    root: &Path,
    config: Option<&Path>,
    filters: &Filters,
    paths: &[PathBuf],
    bundle: &AnswerBundle,
) -> Result<ApplyPlanReport> {
    let planned = collect_plans(root, config, filters, paths)?;
    let by_id: BTreeMap<&str, &PlanItem> = planned
        .plans
        .iter()
        .map(|p| (p.plan_id.as_str(), p))
        .collect();
    let workspace = Workspace::open(root.to_owned(), config, filters)?;
    let spec_lookup = build_spec_lookup(&workspace);

    let mut single_file_edits: BTreeMap<PathBuf, Vec<ByteEdit>> = BTreeMap::new();
    let mut originals: BTreeMap<PathBuf, String> = BTreeMap::new();
    let mut pending_moves: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut applied = 0usize;

    for answer in &bundle.answers {
        let item = by_id
            .get(answer.plan_id.as_str())
            .with_context(|| format!("unknown or stale plan_id `{}`", answer.plan_id))?;
        if let Some(expected_hash) = &answer.file_sha256 {
            ensure!(
                expected_hash == &item.file_sha256,
                "{} changed since --plan was generated; re-run `xpd fix --plan`",
                item.file.display()
            );
        }
        let disk = fs::canonicalize(root.join(&item.file))
            .with_context(|| format!("cannot find {}", item.file.display()))?;
        let source = if let Some(src) = originals.get(&disk) {
            src.clone()
        } else {
            let src = fs::read_to_string(&disk)
                .with_context(|| format!("cannot read {}", disk.display()))?;
            ensure!(
                sha256_hex(src.as_bytes()) == item.file_sha256,
                "{} changed since --plan was generated; re-run `xpd fix --plan`",
                item.file.display()
            );
            originals.insert(disk.clone(), src.clone());
            src
        };
        let tree = syntax::parse(&source);
        let node = node_at_range(&tree, &item.range).with_context(|| {
            format!(
                "plan `{}` no longer matches AST range {:?} in {}",
                item.plan_id,
                item.range,
                item.file.display()
            )
        })?;
        let spec = find_plan_spec(&spec_lookup, &item.rule, item.kind).with_context(|| {
            format!(
                "rule `{}` has no fixPlan specification of kind `{}`",
                item.rule, item.kind
            )
        })?;
        if matches!(spec, FixPlanSpec::RenameModule) {
            let target_rel = required_str(answer, "new_path")?;
            let target_abs = root.join(target_rel);
            pending_moves.push((disk, target_abs));
            applied += 1;
            continue;
        }
        let replacements = execute_single_file_plan(spec, &tree, &source, &node, answer)
            .with_context(|| format!("failed executing plan `{}` ({})", item.plan_id, item.rule))?;
        let entry = single_file_edits.entry(disk).or_default();
        for rep in replacements {
            entry.push(ByteEdit {
                start: rep.range.start,
                end: rep.range.end,
                replacement: rep.text,
            });
        }
        applied += 1;
    }

    let mut files_changed = write_single_file_updates(root, &originals, single_file_edits)?;
    let mut moved = Vec::new();
    for (from, to) in pending_moves {
        let mut plan = plan_move_module(root, &from, &to, SyntaxCheck::Validate)?;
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

    Ok(ApplyPlanReport {
        applied,
        files_changed,
        moved,
    })
}

fn write_single_file_updates(
    root: &Path,
    originals: &BTreeMap<PathBuf, String>,
    single_file_edits: BTreeMap<PathBuf, Vec<ByteEdit>>,
) -> Result<usize> {
    let mut updated_sources: BTreeMap<PathBuf, String> = BTreeMap::new();
    for (disk, edits) in single_file_edits {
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
    if updated_sources.is_empty() {
        return Ok(0);
    }
    let canonical_root = fs::canonicalize(root).or_else(|_| std::path::absolute(root))?;
    let file_edits: Vec<FileEdit<'_>> = updated_sources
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
    let count = file_edits.len();
    write_python_files(&canonical_root, &file_edits)?;
    Ok(count)
}

/// Applies one single-file plan in memory (used by `xpd rules verify-fixes --verify-plans`).
pub(crate) fn apply_plan_in_memory(
    spec: &FixPlanSpec,
    file: File<'_>,
    source: &str,
    range: &std::ops::Range<usize>,
    answer: &PlanAnswer,
) -> Result<String> {
    let tree = syntax::parse(source);
    let node = node_at_range(&tree, range)
        .with_context(|| format!("missing AST node at {:?} in {}", range, file.path.display()))?;
    let replacements = execute_single_file_plan(spec, &tree, source, &node, answer)?;
    let edits: Vec<ByteEdit> = replacements
        .into_iter()
        .map(|r| ByteEdit {
            start: r.range.start,
            end: r.range.end,
            replacement: r.text,
        })
        .collect();
    ensure_nonoverlapping(file.path, &edits)?;
    let after = apply_byte_edits(source, edits);
    validate_python_syntax(file.path, &after)?;
    Ok(after)
}

fn build_spec_lookup(workspace: &Workspace) -> BTreeMap<(String, &'static str), FixPlanSpec> {
    let mut map = BTreeMap::new();
    for pack in &workspace.catalog.packs {
        for rule in workspace.catalog.active_rules(pack) {
            if let Some(spec) = &rule.fix_plan {
                map.entry((rule.id.to_string(), spec.kind_name()))
                    .or_insert_with(|| spec.clone());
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
            positional_index,
            ..
        } => {
            let expr = required_str(answer, "expr")?.trim();
            validate_python_expr(expr)?;
            let call = target_call(node).context("matched node is not inside a call")?;
            let edit = if let Some(kw) = target_kwarg {
                insert_kwarg(&call, source, kw, expr)
                    .with_context(|| format!("cannot insert keyword `{kw}={expr}`"))?
            } else {
                let idx = positional_index.unwrap_or(0);
                insert_positional_arg(&call, source, idx, expr)
                    .with_context(|| format!("cannot insert positional argument `{expr}`"))?
            };
            Ok(vec![edit])
        }
        FixPlanSpec::ChooseKwargEnum {
            kwarg,
            choices,
            replace_existing,
        } => {
            let value = required_str(answer, "value")?.trim();
            ensure!(
                choices.iter().any(|c| c == value),
                "value `{value}` is not among allowed choices {choices:?}"
            );
            validate_python_expr(value)?;
            let call = target_call(node).context("matched node is not inside a call")?;
            let edit = if *replace_existing {
                replace_kwarg_value(&call, kwarg, value)
                    .with_context(|| format!("cannot replace `{kwarg}` with `{value}`"))?
            } else {
                insert_kwarg(&call, source, kwarg, value)
                    .with_context(|| format!("cannot insert `{kwarg}={value}`"))?
            };
            Ok(vec![edit])
        }
        FixPlanSpec::ExtractTypedSchema => {
            let type_name = required_str(answer, "type_name")?.trim();
            validate_identifier(type_name)?;
            let kind = required_str(answer, "kind")?.trim();
            ensure!(
                matches!(kind, "TypedDict" | "NamedTuple"),
                "kind must be TypedDict or NamedTuple, got `{kind}`"
            );
            let fields = parse_fields(answer)?;
            ensure!(!fields.is_empty(), "fields must contain at least one entry");
            build_typed_schema_edits(tree, source, node, type_name, kind, &fields)
        }
        FixPlanSpec::DeferImportSideEffect => {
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
        FixPlanSpec::MigrateScopeRng => {
            let scope_str = required_str(answer, "scope")?.trim();
            let mode = match scope_str {
                "local" => RngScopeMode::Local,
                "param" => RngScopeMode::Param,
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
            migrate_scope_rng_with_params(node, source, mode, seed, var_name)
                .context("scope contains unsupported legacy random construct")
        }
        FixPlanSpec::RefactorBrief { .. } => {
            let replacement = required_str(answer, "replacement")?;
            let target = enclosing_refactor_target(node).unwrap_or_else(|| node.clone());
            Ok(vec![Replacement {
                range: target.range(),
                text: replacement.to_owned(),
            }])
        }
        FixPlanSpec::RenameModule => {
            bail!("rename-module executes at workspace level, not single-file level")
        }
    }
}

fn build_typed_schema_edits(
    tree: &Root,
    source: &str,
    node: &Node<'_>,
    type_name: &str,
    kind: &str,
    fields: &[(String, String)],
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
    edits.push(Replacement {
        range: node.range(),
        text: type_name.to_owned(),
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
                && let Some(key) = syntax::string_literal(&sub)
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

fn find_import_offset(tree: &Root, source: &str) -> usize {
    let mut after_imports = None;
    let mut after_preamble = 0usize;
    let mut saw_code = false;
    for child in tree.root().children() {
        let end = line_end_offset(source, child.range().end);
        match child.kind().as_ref() {
            "comment" if !saw_code && after_imports.is_none() => {
                after_preamble = end;
            }
            "expression_statement"
                if !saw_code
                    && child.named_children().next().is_some_and(|n| {
                        matches!(n.kind().as_ref(), "string" | "concatenated_string")
                    }) =>
            {
                saw_code = true;
                after_preamble = end;
            }
            "future_import_statement" => {
                saw_code = true;
                after_preamble = end;
            }
            "import_statement" | "import_from_statement" => {
                saw_code = true;
                after_imports = Some(end);
            }
            _ => break,
        }
    }
    after_imports.unwrap_or(after_preamble)
}

fn line_end_offset(source: &str, byte: usize) -> usize {
    source[byte..]
        .find('\n')
        .map_or(source.len(), |delta| byte + delta + 1)
}

fn required_str<'a>(answer: &'a PlanAnswer, key: &str) -> Result<&'a str> {
    answer
        .params
        .get(key)
        .and_then(Value::as_str)
        .with_context(|| {
            format!(
                "missing string parameter `{key}` for plan `{}`",
                answer.plan_id
            )
        })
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

fn validate_identifier(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && !name.contains(char::is_whitespace)
            && libcst_native::parse_module(&format!("{name} = None\n"), None).is_ok(),
        "invalid Python identifier `{name}`"
    );
    Ok(())
}

fn validate_python_expr(expr: &str) -> Result<()> {
    ensure!(
        !expr.is_empty() && libcst_native::parse_module(&format!("_x = ({expr})\n"), None).is_ok(),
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
