//! Parameterized fix plans (`metadata.fixPlan`) and deterministic AST/workspace evidence extractors.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::call_edit::target_call;
use super::move_module::importers_of;
use super::plan_ops::{
    ArgSlotSpec, BindingTargetMode, ChainMethodMode, RewriteTargetMode, add_newtypes_details,
    cast_binary_details, chain_method_details, enum_dtype_details, extract_lookup_details,
    inject_binding_arg_details, insert_stmt_before_details, prepend_prefix_details,
    rename_symbol_details, replace_call_args_details, rewrite_call_target_details,
    route_sample_weight_details, scale_comparison_details,
};
use super::rng_migrate::summarize_scope;
use crate::catalog::Filters;
use crate::source::File;
use crate::syntax::{self, Node, Root};
use crate::workspace::Workspace;

/// Which static evidence extractor populates candidates for [`FixPlanSpec::InjectCallArg`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum EvidenceKind {
    GroupCandidates,
    ColumnCandidates,
    SeedCandidates,
    ScopeVariables,
}

/// Target mode for [`FixPlanSpec::ExtractTypedSchema`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SchemaTargetMode {
    #[default]
    Annotation,
    WrapJsonReturn,
}

/// AST node target replaced by [`FixPlanSpec::ReplaceNode`].
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ReplaceTarget {
    #[default]
    Node,
    Statement,
    Call,
    Callee,
    KwargValue,
    Import,
}

/// Rule-level declaration of a typed-hole fix plan in `metadata.fixPlan`.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum FixPlanSpec {
    InjectCallArg {
        #[serde(default, rename = "targetKwarg")]
        target_kwarg: Option<String>,
        #[serde(default, rename = "altKwarg")]
        alt_kwarg: Option<String>,
        #[serde(default, rename = "positionalIndex")]
        positional_index: Option<usize>,
        #[serde(default, rename = "replaceExisting")]
        replace_existing: bool,
        #[serde(default, rename = "defaultValue")]
        default_value: Option<String>,
        #[serde(default = "default_evidence")]
        evidence: EvidenceKind,
    },
    ChooseKwargEnum {
        kwarg: String,
        #[serde(default, rename = "positionalIndex")]
        positional_index: Option<usize>,
        choices: Vec<String>,
        #[serde(default, rename = "replaceExisting")]
        replace_existing: bool,
        #[serde(default)]
        upsert: bool,
    },
    ReplaceCallArgs {
        slots: Vec<ArgSlotSpec>,
        #[serde(default, rename = "extraKwargs")]
        extra_kwargs: BTreeMap<String, String>,
        #[serde(default, rename = "deleteKwargs")]
        delete_kwargs: Vec<String>,
        #[serde(default = "default_evidence")]
        evidence: EvidenceKind,
    },
    InsertStatementBefore {
        template: String,
        #[serde(default, rename = "defaultValue")]
        default_value: Option<String>,
        #[serde(default = "default_evidence")]
        evidence: EvidenceKind,
    },
    InjectBindingArg {
        #[serde(rename = "targetKwarg")]
        target_kwarg: String,
        #[serde(rename = "targetMode")]
        target_mode: BindingTargetMode,
        #[serde(default, rename = "defaultValue")]
        default_value: Option<String>,
        #[serde(default = "default_evidence")]
        evidence: EvidenceKind,
    },
    ChainReceiverMethod {
        mode: ChainMethodMode,
        #[serde(default)]
        method: Option<String>,
        #[serde(default = "default_evidence")]
        evidence: EvidenceKind,
    },
    RenameModule,
    RenameSymbol,
    ExtractTypedSchema {
        #[serde(default)]
        mode: SchemaTargetMode,
    },
    AddNewTypes,
    ReplaceKwargEnumDtype,
    CastBinaryOperand,
    PrependStringPrefix,
    ExtractLookupTable,
    ScaleComparisonSide,
    RouteSampleWeight,
    RewriteCallTarget {
        mode: RewriteTargetMode,
        #[serde(default = "default_evidence")]
        evidence: EvidenceKind,
    },
    DeferImportSideEffect,
    MigrateScopeRng,
    AddProjectDependency {
        package: String,
        #[serde(default)]
        group: Option<String>,
    },
    ReplaceNode {
        #[serde(default)]
        choices: Vec<String>,
        #[serde(default, rename = "defaultValue")]
        default_value: Option<String>,
        #[serde(default)]
        target: ReplaceTarget,
    },
    RefactorBrief {
        contract: String,
        #[serde(default)]
        verify: Option<String>,
    },
}

fn default_evidence() -> EvidenceKind {
    EvidenceKind::ScopeVariables
}

impl FixPlanSpec {
    /// Short kebab-case kind identifier reported in JSON diagnostics and plan bundles.
    pub(crate) fn kind_name(&self) -> &'static str {
        match self {
            Self::InjectCallArg { .. } => "inject-call-arg",
            Self::ChooseKwargEnum { .. } => "choose-kwarg-enum",
            Self::ReplaceCallArgs { .. } => "replace-call-args",
            Self::InsertStatementBefore { .. } => "insert-statement-before",
            Self::InjectBindingArg { .. } => "inject-binding-arg",
            Self::ChainReceiverMethod { .. } => "chain-receiver-method",
            Self::RenameModule => "rename-module",
            Self::RenameSymbol => "rename-symbol",
            Self::ExtractTypedSchema { .. } => "extract-typed-schema",
            Self::AddNewTypes => "add-new-types",
            Self::ReplaceKwargEnumDtype => "replace-kwarg-enum-dtype",
            Self::CastBinaryOperand => "cast-binary-operand",
            Self::PrependStringPrefix => "prepend-string-prefix",
            Self::ExtractLookupTable => "extract-lookup-table",
            Self::ScaleComparisonSide => "scale-comparison-side",
            Self::RouteSampleWeight => "route-sample-weight",
            Self::RewriteCallTarget { .. } => "rewrite-call-target",
            Self::DeferImportSideEffect => "defer-import-side-effect",
            Self::MigrateScopeRng => "migrate-scope-rng",
            Self::AddProjectDependency { .. } => "add-project-dependency",
            Self::ReplaceNode { .. } => "replace-node",
            Self::RefactorBrief { .. } => "refactor-brief",
        }
    }
}

/// Typed input slot required before a [`PlanItem`] can execute deterministically.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct HoleSpec {
    pub(crate) name: String,
    pub(crate) kind: String,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub(crate) choices: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) default: Option<Value>,
}

/// One typed-hole fix plan emitted by `xpd check --plan`.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct PlanItem {
    pub(crate) plan_id: String,
    pub(crate) kind: &'static str,
    pub(crate) rule: String,
    pub(crate) file: PathBuf,
    pub(crate) file_sha256: String,
    pub(crate) line: usize,
    pub(crate) column: usize,
    pub(crate) range: Range<usize>,
    pub(crate) message: String,
    pub(crate) holes: Vec<HoleSpec>,
    pub(crate) evidence: Value,
    pub(crate) candidates: Vec<Value>,
}

/// Collection of plans emitted for a project scan.
#[derive(Debug, Serialize)]
pub(crate) struct PlanBundle {
    pub(crate) root: PathBuf,
    pub(crate) total_plans: usize,
    pub(crate) plans: Vec<PlanItem>,
}

/// One typed answer filling the holes of a [`PlanItem`].
#[derive(Debug, Clone, Deserialize, Serialize)]
pub(crate) struct PlanAnswer {
    pub(crate) plan_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) file_sha256: Option<String>,
    pub(crate) params: BTreeMap<String, Value>,
}

/// Batched answers submitted to `xpd check --apply-plan`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub(crate) struct AnswerBundle {
    pub(crate) answers: Vec<PlanAnswer>,
}

/// Computes a deterministic lowercase hex SHA-256 digest of `bytes`.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Computes a stable 16-hex-character plan ID from rule, relative path, and match byte range.
pub(crate) fn plan_id_for(rule: &str, file: &Path, range: &Range<usize>) -> String {
    let key = format!("{rule}:{}:{}:{}", file.display(), range.start, range.end);
    sha256_hex(key.as_bytes())[..16].to_owned()
}

/// Scans `paths` under `root` and extracts every parameterized fix plan.
pub(crate) fn collect_plans(
    root: &Path,
    config: Option<&Path>,
    filters: &Filters,
    paths: &[PathBuf],
) -> Result<PlanBundle> {
    let (workspace, _, per_file) = Workspace::map_check_sources(
        root.to_owned(),
        config,
        filters,
        paths,
        |file, source, cache, settings, _| {
            let Some(source) = source else {
                return Ok((Vec::new(), crate::package_check::Calls::default()));
            };
            Ok(extract_file_plans_with_calls(
                root, file, source, cache, settings,
            ))
        },
    )?;
    let mut plans: Vec<PlanItem> = Vec::new();
    let mut merged_calls = crate::package_check::Calls::default();
    for (file_plans, calls) in per_file {
        plans.extend(file_plans);
        merged_calls.merge(calls);
    }
    plans.extend(collect_package_check_plans(&workspace, &merged_calls)?);
    plans.sort_by(|a, b| (&a.file, a.range.start, &a.rule).cmp(&(&b.file, b.range.start, &b.rule)));
    let total_plans = plans.len();
    Ok(PlanBundle {
        root: workspace.root,
        total_plans,
        plans,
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

/// Extracts all [`PlanItem`] entries for one scanned source file.
pub(crate) fn extract_file_plans(
    workspace_root: &Path,
    file: File<'_>,
    source: &str,
    cache: &crate::scan::ScanCache<'_>,
    settings: &crate::settings::Settings,
) -> Vec<PlanItem> {
    extract_file_plans_with_calls(workspace_root, file, source, cache, settings).0
}

fn extract_file_plans_with_calls(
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
    let tree = syntax::parse(source);
    let linted = cache.report_parsed(file, source, &tree, settings, crate::scan::ReportMode::Full);
    let calls = linted.calls;
    let file_hash = sha256_hex(source.as_bytes());
    let mut out = Vec::new();
    let mut seen_scopes: BTreeSet<(String, usize)> = BTreeSet::new();
    for found in linted.found {
        if found.fix.is_some() || found.raw_issue().fix.is_some() {
            continue;
        }
        let Some(spec) = found.fix_plan.as_ref() else {
            continue;
        };
        let Some(node) = node_at_range(&tree, &found.range) else {
            continue;
        };
        if matches!(spec, FixPlanSpec::MigrateScopeRng) {
            let scope_start = super::scope::enclosing_scope(&node).map_or(0, |s| s.range().start);
            if !seen_scopes.insert((found.id().to_string(), scope_start)) {
                continue;
            }
        }
        let issue = found.issue();
        let pos = issue
            .position
            .unwrap_or(crate::report::Position { line: 1, column: 1 });
        let (holes, evidence, candidates) =
            build_plan_details(spec, workspace_root, file, &tree, source, &node);
        let rule_name = found.id().to_string();
        let pid = plan_id_for(&rule_name, file.path, &found.range);
        out.push(PlanItem {
            plan_id: pid,
            kind: spec.kind_name(),
            rule: rule_name,
            file: file.path.to_path_buf(),
            file_sha256: file_hash.clone(),
            line: pos.line,
            column: pos.column,
            range: found.range,
            message: issue.message,
            holes,
            evidence,
            candidates,
        });
    }
    (out, calls)
}

/// Finds the innermost AST node in `tree` matching exact byte range `range`.
pub(crate) fn node_at_range<'t>(tree: &'t Root, range: &Range<usize>) -> Option<Node<'t>> {
    tree.root().dfs().filter(|n| n.range() == *range).last()
}

fn build_plan_details(
    spec: &FixPlanSpec,
    workspace_root: &Path,
    file: File<'_>,
    tree: &Root,
    source: &str,
    node: &Node<'_>,
) -> (Vec<HoleSpec>, Value, Vec<Value>) {
    match spec {
        FixPlanSpec::InjectCallArg {
            target_kwarg,
            positional_index,
            default_value,
            evidence,
            ..
        } => inject_call_arg_details(
            node,
            target_kwarg.as_deref(),
            *positional_index,
            default_value.as_deref(),
            *evidence,
        ),
        FixPlanSpec::ChooseKwargEnum {
            kwarg,
            choices,
            replace_existing,
            ..
        } => {
            let mode = if *replace_existing {
                KwargEditMode::Replace
            } else {
                KwargEditMode::Insert
            };
            choose_kwarg_enum_details(node, kwarg, choices, mode)
        }
        FixPlanSpec::ReplaceCallArgs {
            slots,
            extra_kwargs,
            evidence,
            ..
        } => replace_call_args_details(node, slots, extra_kwargs, *evidence),
        FixPlanSpec::InsertStatementBefore {
            template,
            default_value,
            evidence,
        } => insert_stmt_before_details(node, template, default_value.as_deref(), *evidence),
        FixPlanSpec::InjectBindingArg {
            target_kwarg,
            target_mode,
            default_value,
            evidence,
        } => inject_binding_arg_details(
            node,
            target_kwarg,
            *target_mode,
            default_value.as_deref(),
            *evidence,
        ),
        FixPlanSpec::ChainReceiverMethod {
            mode,
            method,
            evidence,
        } => chain_method_details(node, *mode, method.as_deref(), *evidence),
        FixPlanSpec::RenameModule => rename_module_details(workspace_root, file, tree),
        FixPlanSpec::RenameSymbol => rename_symbol_details(node),
        FixPlanSpec::ExtractTypedSchema { .. } => extract_typed_schema_details(node),
        FixPlanSpec::AddNewTypes => add_newtypes_details(node),
        FixPlanSpec::ReplaceKwargEnumDtype => enum_dtype_details(node),
        FixPlanSpec::CastBinaryOperand => cast_binary_details(node),
        FixPlanSpec::PrependStringPrefix => prepend_prefix_details(node),
        FixPlanSpec::ExtractLookupTable => extract_lookup_details(node),
        FixPlanSpec::ScaleComparisonSide => scale_comparison_details(node),
        FixPlanSpec::RouteSampleWeight => route_sample_weight_details(node),
        FixPlanSpec::RewriteCallTarget { mode, evidence } => {
            rewrite_call_target_details(node, *mode, *evidence)
        }
        FixPlanSpec::DeferImportSideEffect => defer_side_effect_details(tree, source, node),
        FixPlanSpec::MigrateScopeRng => migrate_rng_details(node),
        FixPlanSpec::AddProjectDependency { package, group } => {
            let grp = group.as_deref().unwrap_or("dependencies");
            (
                vec![
                    HoleSpec {
                        name: "package".to_owned(),
                        kind: "string".to_owned(),
                        choices: Vec::new(),
                        default: Some(json!(package)),
                    },
                    HoleSpec {
                        name: "group".to_owned(),
                        kind: "enum".to_owned(),
                        choices: vec!["dependencies".to_owned(), "dev".to_owned()],
                        default: Some(json!(grp)),
                    },
                ],
                json!({ "package": package, "group": grp }),
                vec![json!({ "package": package, "group": grp })],
            )
        }
        FixPlanSpec::ReplaceNode {
            choices,
            default_value,
            target,
        } => replace_node_details(node, choices, default_value.as_deref(), *target),
        FixPlanSpec::RefactorBrief { contract, verify } => {
            refactor_brief_details(node, contract, verify.as_deref())
        }
    }
}

fn inject_call_arg_details(
    node: &Node<'_>,
    target_kwarg: Option<&str>,
    positional_index: Option<usize>,
    default_value: Option<&str>,
    evidence: EvidenceKind,
) -> (Vec<HoleSpec>, Value, Vec<Value>) {
    let mut ranked = extract_expr_candidates(node, evidence);
    if let Some(def) = default_value
        && !ranked.iter().any(|c| c == def)
    {
        ranked.push(def.to_owned());
    }
    let default = default_value
        .map(|d| json!(d))
        .or_else(|| ranked.first().map(|c| json!(c)));
    let holes = vec![HoleSpec {
        name: "expr".to_owned(),
        kind: "python-expr".to_owned(),
        choices: Vec::new(),
        default,
    }];
    let mut candidates: Vec<Value> = ranked.iter().map(|c| json!({ "expr": c })).collect();
    if let Some(def) = default_value {
        candidates.insert(0, json!({ "expr": def }));
    }
    let ev = json!({
        "target_kwarg": target_kwarg,
        "positional_index": positional_index,
        "call": target_call(node).map(|c| c.text().into_owned()),
        "ranked_variables": ranked,
    });
    (holes, ev, candidates)
}

#[derive(Clone, Copy)]
enum KwargEditMode {
    Insert,
    Replace,
}

fn choose_kwarg_enum_details(
    node: &Node<'_>,
    kwarg: &str,
    choices: &[String],
    mode: KwargEditMode,
) -> (Vec<HoleSpec>, Value, Vec<Value>) {
    let default = choices.first().map(|c| json!(c));
    let holes = vec![HoleSpec {
        name: "value".to_owned(),
        kind: "enum".to_owned(),
        choices: choices.to_vec(),
        default,
    }];
    let candidates = choices.iter().map(|c| json!({ "value": c })).collect();
    let ev = json!({
        "kwarg": kwarg,
        "replace_existing": matches!(mode, KwargEditMode::Replace),
        "call": target_call(node).map(|c| c.text().into_owned()),
    });
    (holes, ev, candidates)
}

fn rename_module_details(
    workspace_root: &Path,
    file: File<'_>,
    tree: &Root,
) -> (Vec<HoleSpec>, Value, Vec<Value>) {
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
    let holes = vec![HoleSpec {
        name: "new_path".to_owned(),
        kind: "module-path".to_owned(),
        choices: Vec::new(),
        default: Some(json!(suggested)),
    }];
    let candidates = vec![json!({ "new_path": suggested })];
    let ev = json!({
        "top_level_definitions": defs,
        "importers": rel_importers,
        "importer_count": rel_importers.len(),
    });
    (holes, ev, candidates)
}

fn extract_typed_schema_details(node: &Node<'_>) -> (Vec<HoleSpec>, Value, Vec<Value>) {
    let (func_name, param_name, fields) = extract_dict_schema_evidence(node);
    let type_name = suggest_schema_name(func_name.as_deref(), param_name.as_deref());
    let fields_json: Vec<Value> = fields
        .iter()
        .map(|(k, ty)| json!({ "name": k, "type": ty }))
        .collect();
    let holes = vec![
        HoleSpec {
            name: "type_name".to_owned(),
            kind: "identifier".to_owned(),
            choices: Vec::new(),
            default: Some(json!(type_name)),
        },
        HoleSpec {
            name: "kind".to_owned(),
            kind: "enum".to_owned(),
            choices: vec!["TypedDict".to_owned(), "NamedTuple".to_owned()],
            default: Some(json!("TypedDict")),
        },
        HoleSpec {
            name: "fields".to_owned(),
            kind: "field-list".to_owned(),
            choices: Vec::new(),
            default: Some(Value::Array(fields_json.clone())),
        },
    ];
    let candidates = vec![
        json!({ "type_name": type_name, "kind": "TypedDict", "fields": fields_json }),
        json!({ "type_name": type_name, "kind": "NamedTuple", "fields": fields_json }),
    ];
    let ev = json!({
        "function": func_name,
        "parameter": param_name,
        "inferred_fields": fields_json,
    });
    (holes, ev, candidates)
}

fn defer_side_effect_details(
    tree: &Root,
    source: &str,
    node: &Node<'_>,
) -> (Vec<HoleSpec>, Value, Vec<Value>) {
    let stmt = top_level_statement(node);
    let has_main_fn = tree.root().children().any(|n| {
        n.kind() == "function_definition"
            && n.field("name").is_some_and(|name| name.text() == "main")
    });
    let has_main_guard = source.contains("__name__") && source.contains("__main__");
    let holes = vec![
        HoleSpec {
            name: "strategy".to_owned(),
            kind: "enum".to_owned(),
            choices: vec![
                "guard_main".to_owned(),
                "wrap_main".to_owned(),
                "wrap_helper".to_owned(),
            ],
            default: Some(json!("guard_main")),
        },
        HoleSpec {
            name: "func_name".to_owned(),
            kind: "identifier".to_owned(),
            choices: Vec::new(),
            default: Some(json!("main")),
        },
    ];
    let candidates = vec![
        json!({ "strategy": "guard_main", "func_name": "main" }),
        json!({ "strategy": "wrap_main", "func_name": "main" }),
        json!({ "strategy": "wrap_helper", "func_name": "setup_runtime" }),
    ];
    let ev = json!({
        "statement": stmt.map(|s| s.text().into_owned()),
        "has_main_function": has_main_fn,
        "has_main_guard": has_main_guard,
    });
    (holes, ev, candidates)
}

fn migrate_rng_details(node: &Node<'_>) -> (Vec<HoleSpec>, Value, Vec<Value>) {
    let summary = summarize_scope(node);
    let in_fn = summary.in_function;
    let scopes = if in_fn {
        vec!["local".to_owned(), "param".to_owned()]
    } else {
        vec!["local".to_owned()]
    };
    let holes = vec![
        HoleSpec {
            name: "scope".to_owned(),
            kind: "enum".to_owned(),
            choices: scopes,
            default: Some(json!("local")),
        },
        HoleSpec {
            name: "seed".to_owned(),
            kind: "python-expr".to_owned(),
            choices: Vec::new(),
            default: Some(json!("0")),
        },
        HoleSpec {
            name: "var_name".to_owned(),
            kind: "identifier".to_owned(),
            choices: Vec::new(),
            default: Some(json!("rng")),
        },
    ];
    let mut candidates = vec![json!({ "scope": "local", "seed": "0", "var_name": "rng" })];
    if in_fn {
        candidates.push(json!({ "scope": "param", "seed": "0", "var_name": "rng" }));
    }
    let ev = json!({
        "np_alias": summary.np_alias,
        "legacy_call_count": summary.call_count,
        "has_seed_call": summary.has_seed_call,
        "in_function": in_fn,
        "existing_params": summary.existing_params,
    });
    (holes, ev, candidates)
}

fn refactor_brief_details(
    node: &Node<'_>,
    contract: &str,
    verify: Option<&str>,
) -> (Vec<HoleSpec>, Value, Vec<Value>) {
    let stmt = enclosing_refactor_target(node);
    let snippet = stmt
        .as_ref()
        .map_or_else(|| node.text().into_owned(), |n| n.text().into_owned());
    let holes = vec![HoleSpec {
        name: "replacement".to_owned(),
        kind: "python-block".to_owned(),
        choices: Vec::new(),
        default: None,
    }];
    let ev = json!({
        "contract": contract,
        "verify": verify,
        "snippet": snippet,
    });
    (holes, ev, Vec::new())
}

pub(crate) fn extract_expr_candidates(node: &Node<'_>, kind: EvidenceKind) -> Vec<String> {
    let scope = super::scope::enclosing_scope(node).unwrap_or_else(|| node.root().root());
    let mut names = BTreeSet::new();
    for n in scope.dfs() {
        if n.kind() == "identifier"
            && (crate::names::is_bound(&n) || crate::names::is_parameter_name(&n))
        {
            names.insert(n.text().into_owned());
        }
        if kind == EvidenceKind::GroupCandidates && n.kind() == "subscript" {
            let text = n.text();
            if text.len() <= 48 && !text.contains('\n') {
                let low = text.to_ascii_lowercase();
                if low.contains("group")
                    || low.contains("_id")
                    || low.contains("subject")
                    || low.contains("patient")
                    || low.contains("cluster")
                    || low.contains("user")
                {
                    names.insert(text.into_owned());
                }
            }
        }
    }
    let mut scored: Vec<(usize, String)> = names
        .into_iter()
        .map(|name| (score_candidate(&name, kind), name))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored
        .into_iter()
        .filter(|(score, _)| *score > 0 || kind == EvidenceKind::ScopeVariables)
        .take(8)
        .map(|(_, name)| name)
        .collect()
}

fn score_candidate(name: &str, kind: EvidenceKind) -> usize {
    let low = name.to_ascii_lowercase();
    match kind {
        EvidenceKind::GroupCandidates => {
            if low == "groups" || low == "group" {
                100
            } else if low.contains("group") {
                80
            } else if low.contains("patient")
                || low.contains("subject")
                || low.contains("cluster")
                || low.contains("entity")
                || low.ends_with("_id")
                || low.ends_with("_ids")
            {
                60
            } else {
                0
            }
        }
        EvidenceKind::ColumnCandidates => {
            if low.contains("col") || low.contains("feature") || low.contains("key") {
                80
            } else {
                10
            }
        }
        EvidenceKind::SeedCandidates => {
            if low == "seed" || low == "random_state" || low == "rng" {
                100
            } else if low.contains("seed") || low.contains("rng") {
                70
            } else {
                0
            }
        }
        EvidenceKind::ScopeVariables => 10,
    }
}

fn top_level_definitions(tree: &Root) -> Vec<String> {
    let mut defs = Vec::new();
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
        if let Some(def) = target
            && matches!(
                def.kind().as_ref(),
                "function_definition" | "class_definition"
            )
            && let Some(name) = def.field("name")
        {
            defs.push(name.text().into_owned());
        }
    }
    defs
}

fn suggest_module_path(current: &Path, defs: &[String]) -> String {
    let stem = defs.first().map_or_else(
        || "domain_ops".to_owned(),
        |first| {
            let snake = to_snake_case(first);
            let cleaned = snake.trim_start_matches('_');
            if cleaned.is_empty()
                || matches!(
                    cleaned,
                    "util"
                        | "utils"
                        | "helper"
                        | "helpers"
                        | "common"
                        | "misc"
                        | "config"
                        | "types"
                        | "constants"
                        | "handlers"
                )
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

fn to_snake_case(name: &str) -> String {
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

fn extract_dict_schema_evidence(
    node: &Node<'_>,
) -> (Option<String>, Option<String>, Vec<(String, String)>) {
    let func = node.ancestors().find(|a| a.kind() == "function_definition");
    let func_name = func
        .as_ref()
        .and_then(|f| f.field("name"))
        .map(|n| n.text().into_owned());
    let param_name = node
        .ancestors()
        .find(|a| {
            matches!(
                a.kind().as_ref(),
                "typed_parameter" | "typed_default_parameter"
            )
        })
        .and_then(|p| {
            p.field("name")
                .or_else(|| p.named_children().find(|c| c.kind() == "identifier"))
        })
        .map(|n| n.text().into_owned());
    let mut fields: BTreeMap<String, String> = BTreeMap::new();
    if let (Some(func_node), Some(param)) = (&func, &param_name) {
        for n in func_node.dfs() {
            if n.kind() == "subscript"
                && n.field("value").is_some_and(|v| v.text() == *param)
                && let Some(sub) = n.field("subscript")
                && let Some(key) = syntax::string_literal(&sub)
            {
                fields.entry(key).or_insert_with(|| "Any".to_owned());
            } else if n.kind() == "call"
                && let Some(f) = n.field("function")
                && f.kind() == "attribute"
                && f.field("object").is_some_and(|o| o.text() == *param)
                && f.field("attribute")
                    .is_some_and(|a| matches!(a.text().as_ref(), "get" | "setdefault" | "pop"))
                && let Some(args) = n.field("arguments")
            {
                let mut children = args.named_children().filter(|c| c.kind() != "comment");
                if let Some(first) = children.next()
                    && let Some(key) = syntax::string_literal(&first)
                {
                    let inferred = children
                        .next()
                        .map_or_else(|| "Any".to_owned(), |d| infer_literal_type(&d));
                    fields
                        .entry(key)
                        .and_modify(|existing| {
                            if existing == "Any" && inferred != "Any" {
                                existing.clone_from(&inferred);
                            }
                        })
                        .or_insert(inferred);
                }
            }
        }
    }
    if fields.is_empty() {
        fields.insert("value".to_owned(), "Any".to_owned());
    }
    (func_name, param_name, fields.into_iter().collect())
}

fn infer_literal_type(node: &Node<'_>) -> String {
    match node.kind().as_ref() {
        "integer" => "int".to_owned(),
        "float" => "float".to_owned(),
        "string" | "concatenated_string" => "str".to_owned(),
        "true" | "false" => "bool".to_owned(),
        "list" => "list[Any]".to_owned(),
        _ => "Any".to_owned(),
    }
}

fn suggest_schema_name(func_name: Option<&str>, param_name: Option<&str>) -> String {
    let raw = param_name
        .filter(|p| !matches!(*p, "d" | "data" | "obj" | "x" | "kwargs" | "params" | "cfg"))
        .or(func_name)
        .unwrap_or("Record");
    let mut out = String::new();
    for part in raw.split('_').filter(|p| !p.is_empty()) {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.push(first.to_ascii_uppercase());
            out.extend(chars);
        }
    }
    if out.is_empty() {
        out.push_str("Record");
    }
    if !out.ends_with("Spec") && !out.ends_with("Config") && !out.ends_with("Record") {
        out.push_str("Record");
    }
    out
}

pub(crate) fn top_level_statement<'t>(node: &Node<'t>) -> Option<Node<'t>> {
    node.ancestors()
        .chain(std::iter::once(node.clone()))
        .find(|n| n.parent().is_some_and(|p| p.kind() == "module"))
}

pub(crate) fn resolve_replace_target<'t>(
    node: &Node<'t>,
    target: ReplaceTarget,
) -> Option<Node<'t>> {
    match target {
        ReplaceTarget::Node => Some(node.clone()),
        ReplaceTarget::Call => target_call(node),
        ReplaceTarget::Callee => target_call(node)?.field("function"),
        ReplaceTarget::KwargValue => std::iter::once(node.clone())
            .chain(node.ancestors())
            .find(|n| n.kind() == "keyword_argument")?
            .field("value"),
        ReplaceTarget::Import => std::iter::once(node.clone())
            .chain(node.ancestors())
            .find(|n| {
                matches!(
                    n.kind().as_ref(),
                    "import_statement" | "import_from_statement"
                )
            }),
        ReplaceTarget::Statement => {
            std::iter::once(node.clone())
                .chain(node.ancestors())
                .find(|n| {
                    matches!(
                        n.kind().as_ref(),
                        "expression_statement"
                            | "return_statement"
                            | "import_statement"
                            | "import_from_statement"
                            | "for_statement"
                            | "while_statement"
                            | "with_statement"
                            | "if_statement"
                    )
                })
        }
    }
}

fn replace_node_details(
    node: &Node<'_>,
    choices: &[String],
    default_value: Option<&str>,
    target: ReplaceTarget,
) -> (Vec<HoleSpec>, Value, Vec<Value>) {
    let resolved = resolve_replace_target(node, target).unwrap_or_else(|| node.clone());
    let kind = if !choices.is_empty() {
        "enum"
    } else if matches!(target, ReplaceTarget::Statement | ReplaceTarget::Import) {
        "python-stmt"
    } else {
        "python-expr"
    };
    let default = default_value
        .or_else(|| choices.first().map(String::as_str))
        .map(|v| json!(v));
    let mut candidates: Vec<Value> = choices
        .iter()
        .map(|c| json!({ "replacement": c }))
        .collect();
    if let Some(def) = default_value
        && !choices.iter().any(|c| c == def)
    {
        candidates.insert(0, json!({ "replacement": def }));
    }
    let holes = vec![HoleSpec {
        name: "replacement".to_owned(),
        kind: kind.to_owned(),
        choices: choices.to_vec(),
        default,
    }];
    let ev = json!({
        "current_source": resolved.text().into_owned(),
        "node_kind": resolved.kind().as_ref(),
    });
    (holes, ev, candidates)
}

pub(crate) fn enclosing_refactor_target<'t>(node: &Node<'t>) -> Option<Node<'t>> {
    node.ancestors()
        .chain(std::iter::once(node.clone()))
        .find(|n| {
            matches!(
                n.kind().as_ref(),
                "for_statement"
                    | "while_statement"
                    | "with_statement"
                    | "expression_statement"
                    | "return_statement"
            )
        })
}
