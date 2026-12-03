use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::Result;
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::graph::{self, FileGraphPart, Graph};
use crate::ledger::fact_cache::CachedFinding;
use crate::ledger::survey_engine::{self, WorkflowSurvey};
use crate::ledger::survey_snapshot::{SurveyFile, SurveySnapshot};
use crate::ledger::{
    self, AdapterPolicy, LedgerFinding, QuestionCatalog, SurveyOutput, Tree, WorkflowId,
};
use crate::pack::{RuleCandidate, WorkflowRuleSelection, packs_for_workflow};
use crate::scan::{ReportMode, ScanCache};
use crate::source;
use crate::syntax;
use crate::workspace::Workspace;

use super::{CATALOG, Kind, column_adapter};

#[derive(Debug, Serialize)]
pub(super) struct Read {
    pub(super) files: usize,
    graph: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) facts: Option<column_adapter::Facts>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DataPrepFileFacts {
    findings: Vec<CachedFinding<Kind>>,
    graph: FileGraphPart,
}

fn map_rule_kind(name: &str) -> Option<Kind> {
    match name {
        "polars-join-key-unvalidated" => Some(Kind::JoinKeyUnvalidated),
        "polars-silent-dtype-coercion" => Some(Kind::SilentDtypeCoercion),
        _ => Kind::from_str(name, false).ok(),
    }
}

fn matches_data_prep_rule(candidate: RuleCandidate<'_>) -> bool {
    packs_for_workflow(WorkflowId::DataPrep).contains(&candidate.module)
        && map_rule_kind(candidate.public_id).is_some()
}

fn keep_all_compiled(_rule: &crate::rule::Rule) -> bool {
    true
}

struct DataPrepWorkflow<'a> {
    paths: &'a [PathBuf],
    tree: Tree<'a>,
    root: PathBuf,
    directory: PathBuf,
    spec: Option<&'a str>,
    policy: AdapterPolicy,
}

impl WorkflowSurvey for DataPrepWorkflow<'_> {
    type FileFacts = DataPrepFileFacts;
    type RuntimeFacts = Option<column_adapter::Facts>;
    type Output = SurveyOutput<Kind, Read>;

    fn workflow(&self) -> WorkflowId {
        WorkflowId::DataPrep
    }

    fn rule_selection(&self) -> Option<WorkflowRuleSelection<'_>> {
        Some(WorkflowRuleSelection {
            workflow: WorkflowId::DataPrep,
            matches_source: &matches_data_prep_rule,
            matches_compiled: &keep_all_compiled,
        })
    }

    fn survey_file(
        &self,
        file: &SurveyFile,
        root: &syntax::Root,
        lint: Option<(&Workspace, &ScanCache<'_>)>,
    ) -> Self::FileFacts {
        let findings = lint.map_or_else(Vec::new, |(workspace, scan_cache)| {
            check_file(
                workspace,
                scan_cache,
                &file.path,
                &file.text,
                root,
                &file.shown,
                &file.named,
            )
            .iter()
            .map(CachedFinding::from)
            .collect()
        });
        let graph = graph::extract_file_parsed(&file.text, root);
        DataPrepFileFacts { findings, graph }
    }

    fn run_runtime(&self) -> Result<Self::RuntimeFacts> {
        match self
            .spec
            .map(|spec| column_adapter::measure(spec, &self.directory))
            .transpose()
        {
            Ok(facts) => Ok(facts.flatten()),
            Err(error) if self.policy == AdapterPolicy::BestEffort => {
                Ok(Some(column_adapter::Facts {
                    error: Some(error.to_string()),
                    ..column_adapter::Facts::default()
                }))
            }
            Err(error) => Err(error),
        }
    }

    fn aggregate(
        &self,
        _snapshot: &SurveySnapshot,
        entries: Vec<(&SurveyFile, Self::FileFacts)>,
        facts: Self::RuntimeFacts,
    ) -> Result<Self::Output> {
        let mut findings = Vec::new();
        let mut files = Vec::with_capacity(entries.len());
        let mut graph_parts = Vec::with_capacity(entries.len());
        for (file, outcome) in entries {
            findings.extend(outcome.findings.into_iter().map(LedgerFinding::from));
            let relative = file
                .absolute
                .strip_prefix(&self.root)
                .unwrap_or(&file.absolute)
                .to_path_buf();
            files.push(file.absolute.clone());
            graph_parts.push((relative, outcome.graph));
        }
        let checklist = build_checklist(facts.as_ref(), &files, self.paths, self.tree)?;
        Ok(SurveyOutput {
            read: Read {
                files: files.len(),
                graph: Graph::from_file_parts(graph_parts).to_json(),
                facts,
            },
            findings: ledger::named(findings),
            checklist,
        })
    }
}

pub(super) fn survey(
    paths: &[PathBuf],
    tree: Tree<'_>,
    top: Option<&Path>,
    commit: &str,
    spec: Option<&str>,
    policy: AdapterPolicy,
) -> Result<SurveyOutput<Kind, Read>> {
    let snapshot = SurveySnapshot::load_python(paths, tree, top, commit)?;
    survey_on_snapshot(paths, tree, &snapshot, None, spec, policy)
}

pub(super) fn survey_on_snapshot(
    paths: &[PathBuf],
    tree: Tree<'_>,
    snapshot: &SurveySnapshot,
    parsed_roots: Option<&survey_engine::SharedParsedRoots>,
    spec: Option<&str>,
    policy: AdapterPolicy,
) -> Result<SurveyOutput<Kind, Read>> {
    let cwd = std::env::current_dir()?;
    let root = tree.top.unwrap_or(&cwd).to_path_buf();
    let directory = if policy == AdapterPolicy::Required || tree.shown_from.is_some() {
        root.clone()
    } else {
        cwd
    };
    let workflow = DataPrepWorkflow {
        paths,
        tree,
        root,
        directory,
        spec,
        policy,
    };
    survey_engine::run_on_snapshot(paths, tree, snapshot, parsed_roots, &workflow)
}

fn build_checklist(
    facts: Option<&column_adapter::Facts>,
    files: &[PathBuf],
    paths: &[PathBuf],
    tree: Tree<'_>,
) -> Result<Vec<ledger::ChecklistEntry>> {
    let catalog = QuestionCatalog::cached(CATALOG)?;
    let owner = files.first().map_or_else(
        || {
            paths
                .first()
                .map_or_else(String::new, |path| tree.shown(path))
        },
        |path| tree.tracked(path).unwrap_or_else(|| tree.shown(path)),
    );
    let mut checklist = catalog.checklist_for_scope(
        BTreeSet::from([("pipeline".to_owned(), owner.clone())]),
        "pipeline",
        Some("pipeline"),
    );
    let Some(facts) = facts else {
        return Ok(checklist);
    };
    let time_split_col = facts.target.clone().or_else(|| {
        facts
            .columns
            .iter()
            .find(|col| col.datetime)
            .or_else(|| facts.columns.first())
            .map(|col| col.name.clone())
    });
    for column in &facts.columns {
        let is_target = facts.target.as_ref() == Some(&column.name);
        let is_time_split_owner = time_split_col.as_ref() == Some(&column.name);
        let entity = BTreeSet::from([(column.name.clone(), owner.clone())]);
        checklist.extend(
            catalog
                .checklist(entity, "column")
                .into_iter()
                .filter(|item| match item.question.as_str() {
                    "target-loss" | "target-rows" => is_target,
                    "time-split" => is_time_split_owner,
                    "rare-levels" => column.categorical,
                    "model-family" => {
                        !is_target && matches!(facts.model_family.as_str(), "" | "unknown")
                    }
                    "target-leakage" => !is_target,
                    "zero-inflation" => column.zero_share.is_some_and(|share| share > 0.5),
                    "outlier-meaning" | "sentinel-meaning" => column.numeric != Some(false),
                    "duplicate-keys" => column.key_like || facts.duplicate_rows() || is_target,
                    _ => true,
                }),
        );
    }
    Ok(checklist)
}

fn check_file(
    workspace: &Workspace,
    scan_cache: &ScanCache<'_>,
    path: &Path,
    text: &str,
    root: &syntax::Root,
    shown: &str,
    tracked: &str,
) -> Vec<LedgerFinding<Kind>> {
    let linted = scan_cache.report_parsed(
        source::File::on_disk(path),
        text,
        root,
        &workspace.settings,
        ReportMode::FindingsOnly,
    );
    let keyed_joins: BTreeSet<_> = linted
        .found
        .iter()
        .filter_map(|report| {
            let issue = report.issue();
            matches!(
                issue.id.name(),
                "join-key-unvalidated" | "polars-join-key-unvalidated"
            )
            .then_some(issue.position)
        })
        .collect();
    linted
        .found
        .iter()
        .filter_map(move |report| {
            let issue = report.issue();
            let rule = &issue.id;
            let (pack, name) = (rule.package(), rule.name());
            if !packs_for_workflow(WorkflowId::DataPrep).contains(&pack) {
                return None;
            }
            if matches!(
                name,
                "merge-without-validate" | "polars-join-without-validate"
            ) && keyed_joins.contains(&issue.position)
            {
                return None;
            }
            let kind = map_rule_kind(name)?;
            Some(ledger::finding_from_issue(kind, shown, tracked, &issue))
        })
        .collect()
}
