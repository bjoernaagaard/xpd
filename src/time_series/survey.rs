//! File survey and runtime adapter coordination for the `xpd time-series` ledger workflow.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Result, ensure};
use ast_grep_config::RuleConfig;
use ast_grep_language::SupportLang;
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::ledger::adapter_runner::invoke_adapter;
use crate::ledger::fact_cache::CachedFinding;
use crate::ledger::survey_engine::{self, WorkflowSurvey};
use crate::ledger::survey_snapshot::{SurveyFile, SurveySnapshot};
use crate::ledger::{
    self, AdapterPolicy, ChecklistEntry, FindingPlace, LedgerFinding, QuestionCatalog,
    SurveyOutput, Tree, WorkflowId,
};
use crate::pack::{RuleCandidate, WorkflowRuleSelection, packs_for_workflow};
use crate::scan::{ReportMode, ScanCache};
use crate::source;
use crate::syntax;
use crate::workspace::Workspace;

use super::static_rules::{ConditionalFinding, RuntimeCondition};
use super::{CATALOG, Kind, static_rules};

const RUNNER: &str = include_str!("../../py/series_facts.py");

#[derive(Debug, Serialize)]
pub(super) struct Read {
    pub(super) files: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) facts: Option<Value>,
    cv_windows: Vec<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TimeSeriesFileFacts {
    catalog_findings: Vec<CachedFinding<Kind>>,
    static_findings: Vec<ConditionalFinding>,
    cv_windows: Vec<Value>,
}

fn matches_time_series_rule(candidate: RuleCandidate<'_>) -> bool {
    packs_for_workflow(WorkflowId::TimeSeries).contains(&candidate.module)
        && Kind::from_str(candidate.public_id, false).is_ok()
}

fn keep_all_compiled(_rule: &crate::rule::Rule) -> bool {
    true
}

struct TimeSeriesWorkflow<'a> {
    paths: &'a [PathBuf],
    tree: Tree<'a>,
    directory: PathBuf,
    spec: Option<&'a str>,
    policy: AdapterPolicy,
    configs: &'static [RuleConfig<SupportLang>],
}

impl WorkflowSurvey for TimeSeriesWorkflow<'_> {
    type FileFacts = TimeSeriesFileFacts;
    type RuntimeFacts = Option<Value>;
    type Output = SurveyOutput<Kind, Read>;

    fn workflow(&self) -> WorkflowId {
        WorkflowId::TimeSeries
    }

    fn rule_selection(&self) -> Option<WorkflowRuleSelection<'_>> {
        Some(WorkflowRuleSelection {
            workflow: WorkflowId::TimeSeries,
            matches_source: &matches_time_series_rule,
            matches_compiled: &keep_all_compiled,
        })
    }

    fn survey_file(
        &self,
        file: &SurveyFile,
        root: &syntax::Root,
        lint: Option<(&Workspace, &ScanCache<'_>)>,
    ) -> Self::FileFacts {
        let catalog_findings = lint.map_or_else(Vec::new, |(workspace, scan_cache)| {
            check_catalog(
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
        let static_findings =
            static_rules::findings_parsed(self.configs, root, &file.shown, &file.named);
        let cv_windows = static_rules::cv_windows_parsed(root, &file.shown);
        TimeSeriesFileFacts {
            catalog_findings,
            static_findings,
            cv_windows,
        }
    }

    fn run_runtime(&self) -> Result<Self::RuntimeFacts> {
        match self
            .spec
            .map(|command| measure(command, &self.directory))
            .transpose()
        {
            Ok(facts) => Ok(facts),
            Err(error) if self.policy == AdapterPolicy::BestEffort => {
                Ok(Some(json!({"error": error.to_string()})))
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
        let intermittent = facts
            .as_ref()
            .is_some_and(|facts| rows(facts, "series").any(is_intermittent));
        let runtime_gaps = facts.as_ref().is_some_and(|facts| {
            rows(facts, "series").any(|series| series["gaps"].as_u64().is_some_and(|gaps| gaps > 0))
        });
        let mut findings = Vec::new();
        let mut cv_windows = Vec::new();
        let mut first_place = None;
        let file_count = entries.len();
        for (file, outcome) in entries {
            if first_place.is_none() {
                first_place = Some((file.shown.clone(), file.named.clone()));
            }
            findings.extend(
                outcome
                    .catalog_findings
                    .into_iter()
                    .map(LedgerFinding::from),
            );
            for conditional in outcome.static_findings {
                let active = match conditional.condition {
                    RuntimeCondition::Always => true,
                    RuntimeCondition::NeedsIntermittent => intermittent,
                    RuntimeCondition::NeedsRuntimeGaps => runtime_gaps,
                };
                if active {
                    findings.push(LedgerFinding::from(conditional.finding));
                }
            }
            cv_windows.extend(outcome.cv_windows);
        }
        let (shown, tracked) = first_place.unwrap_or_else(|| {
            let shown = self
                .paths
                .first()
                .map_or_else(|| ".".to_owned(), |path| self.tree.shown(path));
            (shown.clone(), shown)
        });
        if let Some(facts) = &facts {
            add_runtime_findings(facts, &shown, &tracked, &mut findings);
        }
        let catalog = QuestionCatalog::cached(CATALOG)?;
        let checklist =
            build_series_checklist(facts.as_ref().unwrap_or(&Value::Null), catalog, &tracked);
        Ok(SurveyOutput::new(
            Read {
                files: file_count,
                facts,
                cv_windows,
            },
            ledger::named(findings),
            checklist,
        ))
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
    let root = tree.top.unwrap_or(&cwd);
    let directory = if policy == AdapterPolicy::Required || tree.shown_from.is_some() {
        root.to_path_buf()
    } else {
        cwd
    };
    let configs = static_rules::configs()?;
    let workflow = TimeSeriesWorkflow {
        paths,
        tree,
        directory,
        spec,
        policy,
        configs,
    };
    survey_engine::run_on_snapshot(paths, tree, snapshot, parsed_roots, &workflow)
}

fn rows<'a>(facts: &'a Value, field: &str) -> impl Iterator<Item = &'a Value> {
    facts[field].as_array().into_iter().flatten()
}

fn measure(adapter: &str, directory: &Path) -> Result<Value> {
    let facts = invoke_adapter(adapter, directory, RUNNER)?;
    ensure!(
        facts["series"].is_array(),
        "time series adapter JSON must have a series array"
    );
    let mut ids = BTreeSet::new();
    for series in rows(&facts, "series") {
        ensure!(
            series["unique_id"]
                .as_str()
                .is_some_and(|id| !id.is_empty() && ids.insert(id))
                && series["is_time_series"].is_boolean(),
            "time series adapter entries need a distinct unique_id and a boolean is_time_series"
        );
    }
    Ok(facts)
}

fn is_intermittent(series: &Value) -> bool {
    matches!(
        series["intermittency"]["class"].as_str(),
        Some("intermittent" | "lumpy")
    )
}

fn check_catalog(
    workspace: &Workspace,
    scan_cache: &ScanCache<'_>,
    path: &Path,
    text: &str,
    root: &syntax::Root,
    shown: &str,
    tracked: &str,
) -> Vec<LedgerFinding<Kind>> {
    scan_cache
        .report_parsed(
            source::File::on_disk(path),
            text,
            root,
            &workspace.settings,
            ReportMode::FindingsOnly,
        )
        .found
        .iter()
        .filter_map(|report| {
            let issue = report.issue();
            let rule = &issue.id;
            if !packs_for_workflow(WorkflowId::TimeSeries).contains(&rule.package()) {
                return None;
            }
            let kind = Kind::from_str(rule.name(), false).ok()?;
            Some(ledger::finding_from_issue(kind, shown, tracked, &issue))
        })
        .collect()
}

fn add_runtime_findings(
    facts: &Value,
    shown: &str,
    tracked: &str,
    findings: &mut Vec<LedgerFinding<Kind>>,
) {
    let mut add = |kind, entity, evidence| {
        findings.push(LedgerFinding {
            kind,
            key: format!("{tracked}\n{entity}"),
            places: vec![FindingPlace::line(shown, 1)],
            evidence,
            weight: 1,
        });
    };
    for series in rows(facts, "series") {
        if series["is_time_series"] == false
            && let Some(id) = series["unique_id"].as_str()
        {
            add(
                Kind::NotATimeSeries,
                id,
                format!(
                    "{id} (warning): stamps or values do not establish a time series. Cadence: {}",
                    series["cadence"]
                ),
            );
        }
    }
    for group in rows(facts, "groups").chain(rows(facts, "clusters")) {
        if group["coherent"] == false
            && let Some(id) = group["entity"].as_str()
        {
            add(
                Kind::IncoherentGroup,
                id,
                format!(
                    "{id} (warning): group members do not share a coherent seasonal profile. Outlying series: {}",
                    group["outliers"]
                ),
            );
        }
    }
}

fn build_series_checklist(
    facts: &Value,
    catalog: &QuestionCatalog,
    owner: &str,
) -> Vec<ChecklistEntry> {
    let mut checklist = if rows(facts, "series").next().is_none() {
        catalog
            .checklist(
                BTreeSet::from([("pipeline".to_owned(), owner.to_owned())]),
                "pipeline",
            )
            .into_iter()
            .filter(|item| matches!(item.question.as_str(), "metric-fit" | "exogenous-future"))
            .collect()
    } else {
        Vec::new()
    };
    for series in rows(facts, "series") {
        let Some(id) = series["unique_id"].as_str() else {
            continue;
        };
        let entities = BTreeSet::from([(id.to_owned(), owner.to_owned())]);
        checklist.extend(catalog.checklist(entities, "series").into_iter().filter_map(|mut item| {
            if series["is_time_series"] == false && item.question != "is-it-time" {
                return None;
            }
            match item.question.as_str() {
                "break-cause" if rows(&series["breaks"], "candidates").count() == 0 => return None,
                "metric-fit" if is_intermittent(series) => {
                    item.look.push_str(" Check the intermittency class and the evaluation findings (random-time-split, mape-on-intermittent, mase-without-train-df). Consider MASE, MAE, RMSSE or pinball. MAPE on an intermittent entity cannot pass.");
                }
                "length-and-history" => {
                    let unsupported = rows(series, "unsupported_periods").any(|_| true);
                    let claimed_too_long = series["cadence"]["n"].as_f64().is_some_and(|n| {
                        rows(series, "claimed_periods").filter_map(Value::as_f64).any(|period| n < 2.0 * period)
                    });
                    if unsupported || claimed_too_long {
                        item.requires_na = true;
                        item.look = format!("{} stamps; declared periods {}. Answer na and explain which unsupported claim was dropped.", series["cadence"]["n"], series["claimed_periods"]);
                    }
                }
                _ => {}
            }
            Some(item)
        }));
    }
    for group in rows(facts, "groups").chain(rows(facts, "clusters")) {
        let Some(id) = group["entity"].as_str() else {
            continue;
        };
        let entities = BTreeSet::from([(id.to_owned(), owner.to_owned())]);
        checklist.extend(catalog.checklist(entities, "group").into_iter().filter_map(
            |mut item| match item.question.as_str() {
                "group-membership" | "strategy" | "derived-knowledge" => {
                    use std::fmt::Write as _;
                    let _ = write!(item.look, " Measured group evidence: {group}");
                    for error in rows(facts, "hierarchy") {
                        if error["max_absolute_error"]
                            .as_f64()
                            .zip(error["threshold"].as_f64())
                            .is_some_and(|(error, threshold)| error > threshold)
                        {
                            let _ = write!(
                                item.look,
                                " Hierarchy parent exceeds its sum tolerance: {error}"
                            );
                        }
                    }
                    Some(item)
                }
                _ => None,
            },
        ));
    }
    checklist
}
