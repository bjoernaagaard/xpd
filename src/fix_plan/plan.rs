//! Parameterized fix plans (`metadata.fixPlan`) and deterministic AST/workspace evidence extractors.

use std::cell::LazyCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde_json::{Value, json};

use super::move_module::importers_of;
use crate::service::Session;
use crate::source::File;
use crate::workspace::Workspace;

use xpd_fix::plan::{FixPlan, FixPlanKind, PlanSite, replace_target};
use xpd_fix::scope::enclosing_definition;
use xpd_project::codemod::symbol_rename::{RenameSite, collect_rename_symbol_evidence};
use xpd_project::workspace_analysis::WorkspaceScope;
use xpd_python::{PyNode, SynField, SynKind, SyntaxView};

pub(crate) use crate::fix_spec::FixPlanSpec;
use crate::fix_spec::ReplaceTarget;
pub(crate) use xpd_fix::plan::{
    AnswerBundle, HoleSpec, PlanAnswer, PlanBundle, PlanItem, plan_id_for, sha256_hex,
};

/// Scans `paths` and returns both the opened [`Workspace`] and extracted [`PlanBundle`].
pub(crate) fn collect_plans_with_workspace(
    session: &Session,
    paths: &[PathBuf],
) -> Result<(Workspace, PlanBundle)> {
    let (workspace, files, per_file) =
        Workspace::map_check_sources(session, paths, |file, source, cache, settings, _| {
            let Some(source) = source else {
                return Ok((Vec::new(), crate::package_check::Calls::default(), None));
            };
            let (file_plans, calls) =
                extract_file_plans_with_calls(&session.root, file, source, cache, settings);
            Ok((file_plans, calls, Some(source.to_owned())))
        })?;
    let mut plans: Vec<PlanItem> = Vec::new();
    let mut merged_calls = crate::package_check::Calls::default();
    let mut sources: Vec<Option<String>> = Vec::with_capacity(per_file.len());
    for (file_plans, calls, source) in per_file {
        plans.extend(file_plans);
        merged_calls.merge(calls);
        sources.push(source);
    }
    plans.extend(collect_package_check_plans(&workspace, &merged_calls)?);
    plans.extend(collect_unused_dependency_plans(&workspace)?);
    plans.extend(collect_workspace_plans(
        &workspace, paths, &files, &sources,
    )?);
    let renames: Vec<_> = plans
        .iter_mut()
        .filter(|plan| plan.kind == "rename-symbol")
        .collect();
    let sites: Vec<_> = renames
        .iter()
        .map(|plan| RenameSite {
            file: &plan.file,
            range: &plan.range,
        })
        .collect();
    let evidence = collect_rename_symbol_evidence(&workspace.root, paths, &sites);
    for (plan, extra) in renames.into_iter().zip(evidence) {
        if let Some(extra) = extra
            && let Some(fields) = plan.evidence.as_object_mut()
            && let Value::Object(details) = serde_json::to_value(extra)?
        {
            fields.extend(details);
        }
    }
    plans.sort_by(|a, b| (&a.file, a.range.start, &a.rule).cmp(&(&b.file, b.range.start, &b.rule)));
    let total_plans = plans.len();
    let bundle = PlanBundle {
        root: workspace.root.clone(),
        total_plans,
        plans,
    };
    Ok((workspace, bundle))
}

/// Plans for in-memory workspace verification (`xtask verify-fixes --verify-plans`).
pub(crate) fn collect_workspace_plans_in_memory(
    workspace: &Workspace,
    root: &Path,
    files: &[PathBuf],
    sources: &[Option<String>],
) -> Result<Vec<PlanItem>> {
    let pass = crate::workspace_rules::run_in_memory(
        root,
        &workspace.catalog,
        files,
        sources,
        WorkspaceScope::FullProject,
        &workspace.settings.untangle,
    )?;
    Ok(build_workspace_plan_items(
        workspace,
        pass.issues,
        files,
        sources,
    ))
}

/// Plans for the cross-module findings of the workspace pass: confirmed deletions, and a
/// refactor brief for each finding that no rewrite settles, such as a duplicated definition.
fn collect_workspace_plans(
    workspace: &Workspace,
    paths: &[PathBuf],
    files: &[PathBuf],
    sources: &[Option<String>],
) -> Result<Vec<PlanItem>> {
    let pass = crate::workspace_rules::run(
        &workspace.root,
        paths,
        &workspace.catalog,
        files,
        sources,
        &workspace.settings.untangle,
    )?;
    Ok(build_workspace_plan_items(
        workspace,
        pass.issues,
        files,
        sources,
    ))
}

pub(crate) fn build_workspace_plan_items(
    workspace: &Workspace,
    issues: Vec<crate::report::Issue>,
    files: &[PathBuf],
    sources: &[Option<String>],
) -> Vec<PlanItem> {
    let source_by_file: BTreeMap<&Path, &str> = files
        .iter()
        .zip(sources.iter())
        .filter_map(|(path, src)| Some((path.as_path(), src.as_deref()?)))
        .collect();
    let mut out = Vec::new();
    for issue in issues {
        if issue.fix.is_some() {
            continue;
        }
        let Some(kind) = issue.fix_plan else {
            continue;
        };
        let Some(&src) = source_by_file.get(issue.file.as_path()) else {
            continue;
        };
        let view = LazyCell::new(|| SyntaxView::parse(src));
        let file_hash = sha256_hex(src.as_bytes());
        let line = issue.position.map_or(1, |p| p.line);
        let column = issue.position.map_or(1, |p| p.column);
        let range = match kind {
            crate::fix_spec::FixPlanKind::DeleteOrphanedModule => 0..src.len(),
            crate::fix_spec::FixPlanKind::DeleteUnreferencedDef => line_byte_range(src, line),
            crate::fix_spec::FixPlanKind::ReplaceNode
                if issue.id.name() == "private-import-reexport" =>
            {
                out.extend(workspace_reexport_plan(issue, src, file_hash, line, column));
                continue;
            }
            _ => {
                out.extend(workspace_spec(workspace, kind, &issue).and_then(|spec| {
                    workspace_statement_plan(&spec, issue, view.root(src), file_hash, line, column)
                }));
                continue;
            }
        };
        let rule_name = issue.id.to_string();
        let pid = plan_id_for(&rule_name, &issue.file, &range);
        let holes = vec![HoleSpec {
            name: "confirm_delete".to_owned(),
            kind: "boolean".to_owned(),
            choices: Vec::new(),
            default: None,
        }];
        let evidence = match kind {
            crate::fix_spec::FixPlanKind::DeleteOrphanedModule => json!({
                "file": issue.file.display().to_string(),
                "loc": src.lines().count(),
                "top_level_definitions": top_level_definitions(view.root(src)),
            }),
            crate::fix_spec::FixPlanKind::DeleteUnreferencedDef => json!({
                "file": issue.file.display().to_string(),
                "line": line,
                "snippet": &src[range.clone()],
            }),
            _ => Value::Null,
        };
        out.push(PlanItem {
            plan_id: pid,
            kind: kind.as_str(),
            rule: rule_name,
            file: issue.file,
            file_sha256: file_hash,
            line,
            column,
            range,
            message: issue.message,
            holes,
            evidence,
            candidates: vec![json!({ "confirm_delete": true })],
        });
    }
    out
}

fn line_byte_range(src: &str, line: usize) -> Range<usize> {
    let target_line = line.saturating_sub(1);
    let mut offset = 0usize;
    for (idx, part) in src.split_inclusive('\n').enumerate() {
        if idx == target_line {
            let trimmed = part.trim_end_matches(['\r', '\n']);
            return offset..offset + trimmed.len();
        }
        offset += part.len();
    }
    0..0
}

/// A `replace-node` import-path plan for a proven `untangle/private-import-reexport` finding.
fn workspace_reexport_plan(
    issue: crate::report::Issue,
    src: &str,
    file_sha256: String,
    line: usize,
    column: usize,
) -> Option<PlanItem> {
    let (range, replacement) = xpd_rules::workspace::reexport::reexport_rewrite(
        SyntaxView::parse(src).root(src),
        line,
        issue.symbol.as_deref()?,
    )?;
    let choices = vec![replacement];
    let rule = issue.id.to_string();
    let candidates: Vec<Value> = choices
        .iter()
        .map(|choice| json!({ "replacement": choice }))
        .collect();
    let evidence = json!({
        "current_source": &src[range.clone()],
        "node_kind": "import_from_statement",
        "public_reexports": choices,
    });
    Some(PlanItem {
        plan_id: plan_id_for(&rule, &issue.file, &range),
        kind: crate::fix_spec::FixPlanKind::ReplaceNode.as_str(),
        rule,
        file: issue.file,
        file_sha256,
        line,
        column,
        range,
        message: issue.message,
        holes: vec![HoleSpec {
            name: "replacement".to_owned(),
            kind: "enum".to_owned(),
            default: choices.first().map(|c| json!(c)),
            choices,
        }],
        evidence,
        candidates,
    })
}

fn declared_fix_plan_spec(
    workspace: &Workspace,
    id: &crate::rule_id::RuleId,
) -> Option<FixPlanSpec> {
    workspace
        .catalog
        .packs
        .iter()
        .filter(|pack| pack.module == id.package())
        .flat_map(|pack| workspace.catalog.active_rules(pack))
        .find(|rule| rule.id == *id)
        .and_then(|rule| rule.fix_plan.clone())
}

fn format_related_places(related: &[crate::report::RelatedLocation]) -> Vec<String> {
    related
        .iter()
        .map(|place| match place.position {
            Some(pos) => format!("{}:{}", place.file.display(), pos.line),
            None => place.file.display().to_string(),
        })
        .collect()
}

/// What a plan of `kind` asks about a workspace finding: what its rule declares, or a brief from
/// its message.
fn workspace_spec(
    workspace: &Workspace,
    kind: FixPlanKind,
    issue: &crate::report::Issue,
) -> Option<FixPlanSpec> {
    let declared = declared_fix_plan_spec(workspace, &issue.id).filter(|spec| spec.kind() == kind);
    match kind {
        FixPlanKind::RenameSymbol => Some(FixPlanSpec::RenameSymbol),
        FixPlanKind::ReplaceNode => Some(declared.unwrap_or(FixPlanSpec::ReplaceNode {
            choices: Vec::new(),
            default_value: None,
            example: None,
            target: ReplaceTarget::Statement,
        })),
        FixPlanKind::RefactorBrief => {
            let brief = declared
                .unwrap_or_else(|| crate::fix_spec::rule_refactor_brief(&issue.id, &issue.message));
            let FixPlanSpec::RefactorBrief { contract, verify } = brief else {
                return None;
            };
            let verify =
                verify.or_else(|| Some(format!("uvx xpd@latest check . --rule {}", issue.id)));
            Some(FixPlanSpec::RefactorBrief { contract, verify })
        }
        _ => None,
    }
}

/// The plan that `spec` asks for at the statement on the line of a workspace finding.
fn workspace_statement_plan(
    spec: &FixPlanSpec,
    issue: crate::report::Issue,
    tree: PyNode<'_>,
    file_sha256: String,
    line: usize,
    column: usize,
) -> Option<PlanItem> {
    let mut node = statement_at_line(tree, line)?;
    if let FixPlanSpec::ReplaceNode { target, .. } = spec {
        node = replace_target(node, *target).unwrap_or(node);
    }
    let mut plan = spec.ask(node)?;
    if !issue.related.is_empty() || plan.kind == FixPlanKind::RefactorBrief {
        plan.evidence["places"] = json!(format_related_places(&issue.related));
    }
    Some(plan.at(PlanSite {
        rule: issue.id.to_string(),
        file: issue.file,
        file_sha256,
        line,
        column,
        range: node.range(),
        message: issue.message,
    }))
}

/// The definition or statement that starts on the 1-based `line`, outermost first.
fn statement_at_line(tree: PyNode<'_>, line: usize) -> Option<PyNode<'_>> {
    tree.dfs().find(|node| {
        node.line() == line
            && node.parent().is_some_and(|parent| {
                matches!(
                    parent.kind(),
                    SynKind::Module | SynKind::Block | SynKind::DecoratedDefinition
                )
            })
            && node.kind() != SynKind::Comment
    })
}

fn collect_package_check_plans(
    workspace: &Workspace,
    calls: &crate::package_check::Calls,
) -> Result<Vec<PlanItem>> {
    let issues = workspace.package_issues(calls)?;
    if issues.is_empty() {
        return Ok(Vec::new());
    }
    let Some(pyproject_path) = crate::package_check::nearest_pyproject(&workspace.root) else {
        return Ok(Vec::new());
    };
    let Ok(toml_src) = fs::read_to_string(&pyproject_path) else {
        return Ok(Vec::new());
    };
    let rel_path = pyproject_path
        .strip_prefix(&workspace.root)
        .unwrap_or(&pyproject_path)
        .to_path_buf();
    let file_hash = sha256_hex(toml_src.as_bytes());
    let mut out = Vec::new();
    for issue in issues {
        let Some(check) = workspace
            .catalog
            .packs
            .iter()
            .filter(|pack| pack.module == issue.id.package())
            .flat_map(|pack| pack.package_checks.iter())
            .find(|check| check.id == issue.id.name())
        else {
            continue;
        };
        let group = check.target_dep_group().to_owned();
        let rule_name = issue.id.to_string();
        let pid = plan_id_for(&rule_name, &rel_path, &(0..0));
        let holes = vec![
            HoleSpec {
                name: "package".to_owned(),
                kind: "string".to_owned(),
                choices: Vec::new(),
                default: Some(json!(check.package)),
            },
            HoleSpec {
                name: "group".to_owned(),
                kind: "enum".to_owned(),
                choices: vec!["dependencies".to_owned(), "dev".to_owned()],
                default: Some(json!(group)),
            },
        ];
        let candidates = vec![json!({ "package": check.package, "group": group })];
        let evidence = json!({
            "manifest": rel_path.display().to_string(),
            "package": check.package,
            "group": group,
        });
        out.push(PlanItem {
            plan_id: pid,
            kind: "add-project-dependency",
            rule: rule_name,
            file: rel_path.clone(),
            file_sha256: file_hash.clone(),
            line: 1,
            column: 1,
            range: 0..0,
            message: issue.message,
            holes,
            evidence,
            candidates,
        });
    }
    Ok(out)
}

/// One `remove-project-dependency` plan per `untangle/unused-dependency` warning: a local text
/// edit to `pyproject.toml` that never runs uv.
fn collect_unused_dependency_plans(workspace: &Workspace) -> Result<Vec<PlanItem>> {
    let issues = workspace.dependency_issues()?;
    let Some(issue) = issues.first() else {
        return Ok(Vec::new());
    };
    let pyproject_path = workspace.root.join(&issue.file);
    let toml_src = fs::read_to_string(&pyproject_path)
        .map_err(|error| anyhow::anyhow!("cannot read {}: {error}", pyproject_path.display()))?;
    let file_hash = sha256_hex(toml_src.as_bytes());
    Ok(issues
        .into_iter()
        .filter_map(|issue| {
            let package = issue.symbol.clone()?;
            let line = issue.position.map_or(1, |position| position.line);
            let rule_name = issue.id.to_string();
            Some(PlanItem {
                plan_id: plan_id_for(&rule_name, &issue.file, &(line..line)),
                kind: "remove-project-dependency",
                rule: rule_name,
                file: issue.file.clone(),
                file_sha256: file_hash.clone(),
                line,
                column: 1,
                range: 0..0,
                message: issue.message,
                holes: vec![HoleSpec {
                    name: "package".to_owned(),
                    kind: "string".to_owned(),
                    choices: Vec::new(),
                    default: Some(json!(package)),
                }],
                evidence: json!({
                    "manifest": issue.file.display().to_string(),
                    "package": package,
                    "next": "run `uv lock` to refresh uv.lock",
                }),
                candidates: vec![json!({ "package": package })],
            })
        })
        .collect())
}

/// Extracts all [`PlanItem`] entries from an already-parsed and linted file without re-scanning.
pub(crate) fn extract_file_plans_from_linted(
    workspace_root: &Path,
    file: File<'_>,
    source: &str,
    linted: &crate::scan::Linted,
) -> Vec<PlanItem> {
    let language = crate::source::language_of(file.path);
    if language != ast_grep_language::SupportLang::Python {
        return Vec::new();
    }
    let file_hash = sha256_hex(source.as_bytes());
    let mut out = Vec::new();
    let mut seen_scopes: BTreeSet<(String, usize)> = BTreeSet::new();
    let view = LazyCell::new(|| SyntaxView::parse(source));
    for found in &linted.found {
        if found.fix.is_some() || found.raw_issue().fix.is_some() {
            continue;
        }
        let Some(spec) = found.fix_plan.as_ref() else {
            continue;
        };
        let Some(node) = view.root(source).spanning(&found.range).last() else {
            continue;
        };
        if matches!(spec, FixPlanSpec::MigrateScopeRng) {
            let scope = enclosing_definition(node).map_or(0, |scope| scope.range().start);
            if !seen_scopes.insert((found.id().to_string(), scope)) {
                continue;
            }
        }
        let plan = match spec {
            FixPlanSpec::RenameModule => {
                Some(rename_module_plan(workspace_root, file, node.root()))
            }
            FixPlanSpec::DeleteOrphanedModule => Some(FixPlan::deletion(
                spec.kind(),
                json!({
                    "file": file.path.display().to_string(),
                    "top_level_definitions": top_level_definitions(node.root()),
                }),
            )),
            _ => spec.ask(node),
        };
        let issue = found.issue();
        let position = issue
            .position
            .unwrap_or(crate::report::Position { line: 1, column: 1 });
        out.extend(plan.map(|plan| {
            plan.at(PlanSite {
                rule: found.id().to_string(),
                file: file.path.to_path_buf(),
                file_sha256: file_hash.clone(),
                line: position.line,
                column: position.column,
                range: found.range.clone(),
                message: issue.message,
            })
        }));
    }
    out
}

pub(crate) fn extract_file_plans_with_calls(
    workspace_root: &Path,
    file: File<'_>,
    source: &str,
    cache: &crate::scan::ScanCache<'_>,
    settings: &crate::settings::Settings,
) -> (Vec<PlanItem>, crate::package_check::Calls) {
    let language = crate::source::language_of(file.path);
    if language != ast_grep_language::SupportLang::Python {
        return (Vec::new(), crate::package_check::Calls::default());
    }
    let linted = cache.report(file, source, settings);
    let out = extract_file_plans_from_linted(workspace_root, file, source, &linted);
    (out, linted.calls)
}

fn rename_module_plan(workspace_root: &Path, file: File<'_>, tree: PyNode<'_>) -> FixPlan {
    let defs = top_level_definitions(tree);
    let importers = file
        .disk
        .and_then(|disk| fs::canonicalize(disk).ok())
        .and_then(|abs| importers_of(workspace_root, &abs).ok())
        .unwrap_or_default();
    let rel_importers: Vec<String> = importers
        .iter()
        .map(|p| {
            p.strip_prefix(workspace_root)
                .unwrap_or(p)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    let suggested = suggest_module_path(file.path, &defs);
    FixPlan {
        kind: FixPlanKind::RenameModule,
        holes: vec![HoleSpec::new("new_path", "module-path").or(suggested.clone())],
        evidence: json!({
            "top_level_definitions": defs,
            "importers": rel_importers,
            "importer_count": rel_importers.len(),
        }),
        candidates: vec![json!({ "new_path": suggested })],
    }
}

fn top_level_definitions(tree: PyNode<'_>) -> Vec<String> {
    tree.children()
        .filter_map(|child| {
            let target = if child.kind() == SynKind::DecoratedDefinition {
                child.field(SynField::Definition)?
            } else {
                child
            };
            if !matches!(
                target.kind(),
                SynKind::FunctionDefinition | SynKind::ClassDefinition
            ) {
                return None;
            }
            Some(target.field(SynField::Name)?.text().to_owned())
        })
        .collect()
}

fn suggest_module_path(current: &Path, defs: &[String]) -> String {
    let stem = defs.first().map_or_else(
        || "domain_ops".to_owned(),
        |first| {
            let snake = to_snake_case(first);
            let cleaned = snake.trim_start_matches('_');
            if cleaned.is_empty()
                || cleaned == "base"
                || crate::discover::conventions::VAGUE_MODULE_STEMS.contains(&cleaned)
            {
                "domain_ops".to_owned()
            } else {
                cleaned.to_owned()
            }
        },
    );
    let file_name = format!("{stem}.py");
    current
        .parent()
        .map_or_else(|| PathBuf::from(&file_name), |dir| dir.join(&file_name))
        .to_string_lossy()
        .replace('\\', "/")
}

pub(crate) fn to_snake_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for (i, ch) in name.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if i > 0 && !out.ends_with('_') {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}
