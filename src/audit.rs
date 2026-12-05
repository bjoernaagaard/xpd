//! Unified read-only `xpd audit` command aggregating `xpd check`, static ledger workflows,
//! `--since` regression deltas, and recorded ledger debt without executing project code.

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::OnceLock;

use anyhow::{Context, Result};
use rayon::prelude::*;
use serde::Serialize;

use crate::catalog::Filters;
use crate::ledger::{self, AuditSurvey, RecordedDebt, Tree, WorkflowId};
use crate::output::Format;
use crate::report::{Issue, Position};
use crate::severity::Severity;
use crate::workspace::Workspace;

mod next_step;

/// Default static workflows run when `--workflows` is not passed.
const DEFAULT_WORKFLOWS: &[WorkflowId] = &[
    WorkflowId::Untangle,
    WorkflowId::Harden,
    WorkflowId::Optimize,
    WorkflowId::Discover,
];

/// Maximum regression entries printed inline in text mode.
const MAX_TEXT_REGRESSIONS: usize = 20;

/// Run a unified, read-only audit across `xpd check` and registered static ledger workflows.
///
/// Aggregates linter issue counts, static workflow findings, optional `--since` regression deltas
/// with file and line locations, and recorded ledger debt from the worktree store without
/// executing project code or runtime adapters.
#[derive(Debug, clap::Args)]
#[command(after_long_help = "Examples:
  xpd audit
  xpd audit src/ --format json
  xpd audit src/ --strict-clean
  xpd audit src/ --since HEAD~1 --fail-on-debt-increase
  xpd audit src/ --since HEAD~1 --fail-on-regression
  xpd audit src/ --workflows untangle,harden,optimize,discover
  xpd audit src/ --workflows all --format json")]
pub(crate) struct AuditArgs {
    /// Files or directories to audit (directories respect .gitignore).
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,
    /// Compare findings against this commit and report new and resolved counts.
    #[arg(long, value_name = "COMMIT")]
    since: Option<String>,
    /// Comma-separated static workflows to run, or `all` for every registered workflow.
    #[arg(long, value_delimiter = ',')]
    workflows: Vec<String>,
    /// Exit 1 when `--since` detects net new issues or findings, or when `check` finds errors.
    #[arg(long)]
    fail_on_regression: bool,
    /// Exit 1 for newly accepted findings or checklist exceptions. Compare with the previous run
    /// by default, or with runs finished at or before the commit given by `--since`.
    #[arg(long)]
    fail_on_debt_increase: bool,
    /// Exit 1 for any check error or warning, doctor drift, blocking workflow finding, open fix, or
    /// newly accepted debt. The report's `next` names the one command to run until it exits 0.
    #[arg(long)]
    strict_clean: bool,
    /// Output format. Default: text on a terminal, json otherwise.
    #[arg(long, value_enum)]
    format: Option<Format>,
    /// Maximum worker threads to use (overrides `RAYON_NUM_THREADS` and the default cap of 8).
    #[arg(short = 'j', long, visible_alias = "threads", value_name = "NUM")]
    pub(crate) jobs: Option<NonZeroUsize>,
}

/// Summary of `xpd check` diagnostics for an audit run.
#[derive(Debug, Serialize)]
struct CheckSummary {
    total: usize,
    errors: usize,
    warnings: usize,
    info: usize,
    hints: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    was: Option<usize>,
    #[serde(rename = "new", skip_serializing_if = "Option::is_none")]
    fresh: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resolved: Option<usize>,
}

/// Summary of one static ledger workflow inside an audit report.
#[derive(Debug, Serialize)]
struct WorkflowSummary {
    workflow: WorkflowId,
    findings: usize,
    checklist_items: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    was: Option<usize>,
    #[serde(rename = "new", skip_serializing_if = "Option::is_none")]
    fresh: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resolved: Option<usize>,
    by_kind: BTreeMap<String, usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    debt: Option<RecordedDebt>,
}

/// One newly introduced issue or finding (or blocking `check` error without `--since`).
#[derive(Debug, Clone, Serialize)]
struct AuditRegression {
    source: String,
    kind: String,
    place: String,
    message: String,
}

/// Aggregate totals across `check` and all audited workflows.
#[derive(Debug, Serialize)]
struct AuditTotals {
    check_issues: usize,
    workflow_findings: usize,
    checklist_items: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    new_check_issues: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resolved_check_issues: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    new_workflow_findings: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resolved_workflow_findings: Option<usize>,
    accepted_findings: usize,
    accepted_checklist: usize,
    new_accepted_findings: usize,
    new_accepted_checklist: usize,
    open_fixes: usize,
}

/// Complete JSON report emitted by `xpd audit --format json`.
#[derive(Debug, Serialize)]
struct AuditReport {
    schema_version: u32,
    paths: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    since: Option<String>,
    check: CheckSummary,
    workflows: Vec<WorkflowSummary>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    regressions: Vec<AuditRegression>,
    #[serde(skip_serializing_if = "Option::is_none")]
    doctor: Option<crate::doctor::DoctorAuditSummary>,
    totals: AuditTotals,
    regression: bool,
    debt_increased: bool,
    strict_clean: bool,
    next: Option<next_step::NextStep>,
}

/// Snapshot of `check` issues and all selected workflow surveys at one tree.
struct TreeAudit {
    issues: Vec<IssueRecord>,
    severities: SeverityCounts,
    workflows: Vec<(WorkflowId, AuditSurvey)>,
}

/// Stable fingerprint for comparing `xpd check` issues across commits.
type IssueKey = (String, String, String);

/// Captured `xpd check` issue with its fingerprint, severity, and display place.
struct IssueRecord {
    key: IssueKey,
    severity: Severity,
    place: String,
}

/// Severity tally for a single `xpd check` pass.
#[derive(Debug, Default, Clone, Copy)]
struct SeverityCounts {
    total: usize,
    errors: usize,
    warnings: usize,
    info: usize,
    hints: usize,
}

impl AuditArgs {
    /// Runs the unified read-only audit and prints text or JSON output.
    pub(crate) fn run(self, default: Format) -> Result<ExitCode> {
        let selected = resolve_workflows(&self.workflows)?;
        let top = ledger::git_repository(&self.paths[0]);
        let current_tree = Tree {
            top: top.as_deref(),
            shown_from: None,
        };
        let current = run_tree_audit(&self.paths, current_tree, top.as_deref(), "HEAD", &selected)?;
        let baseline = match &self.since {
            Some(commit) => {
                let repo = top.as_deref().with_context(|| {
                    format!(
                        "{} is in no git repository, which --since needs",
                        self.paths[0].display()
                    )
                })?;
                let snapshot = ledger::at_commit(&self.paths, repo, commit, |then, tree, hash| {
                    run_tree_audit(then, tree, Some(repo), hash, &selected)
                })?;
                Some((commit.clone(), snapshot))
            }
            None => None,
        };
        let debt = match top.as_deref() {
            Some(repo) => ledger::recorded_ledger_debt(repo, &selected, self.since.as_deref())?,
            None => BTreeMap::new(),
        };
        let audit_root = if self.paths[0].is_dir() {
            self.paths[0].clone()
        } else {
            self.paths[0]
                .parent()
                .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
        };
        let doctor = crate::doctor::audit_summary(&audit_root);
        let mut report = build_report(&self.paths, current, baseline, debt, doctor);
        report.next = next_step::next_step(&report, &audit_root);
        match self.format.unwrap_or(default) {
            Format::Json => println!("{}", serde_json::to_string(&report)?),
            Format::Text => print!("{}", format_text(&report)),
        }
        if (self.fail_on_regression && report.regression)
            || (self.fail_on_debt_increase && report.debt_increased)
            || (self.strict_clean && !report.strict_clean)
        {
            Ok(ExitCode::from(1))
        } else {
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn resolve_workflows(requested: &[String]) -> Result<Vec<WorkflowId>> {
    if requested.is_empty() {
        return Ok(DEFAULT_WORKFLOWS.to_vec());
    }
    if requested
        .iter()
        .any(|name| name.trim().eq_ignore_ascii_case("all"))
    {
        return Ok(WorkflowId::ALL.to_vec());
    }
    let mut out = Vec::new();
    for raw in requested {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let workflow: WorkflowId = trimmed.parse()?;
        if !out.contains(&workflow) {
            out.push(workflow);
        }
    }
    if out.is_empty() {
        Ok(DEFAULT_WORKFLOWS.to_vec())
    } else {
        Ok(out)
    }
}

fn run_tree_audit(
    paths: &[PathBuf],
    tree: Tree<'_>,
    top: Option<&Path>,
    commit: &str,
    workflows: &[WorkflowId],
) -> Result<TreeAudit> {
    let (check_res, workflows_res) = rayon::join(
        || {
            let root = ledger::rules_workspace_root(paths, tree);
            let (workspace, scanned) =
                Workspace::scan_check_with_fix(root, None, &Filters::default(), paths, None)?;
            let check_report = workspace.check_report(scanned, 0)?;
            Ok::<_, anyhow::Error>(summarize_issues(&check_report.issues, tree))
        },
        || run_audit_workflows(paths, tree, top, commit, workflows),
    );
    let (issues, severities) = check_res?;
    let surveyed = workflows_res?;
    Ok(TreeAudit {
        issues,
        severities,
        workflows: surveyed,
    })
}

fn partition_audit_workflows(
    workflows: &[WorkflowId],
) -> (Vec<crate::enhance::Track>, Vec<WorkflowId>, Vec<WorkflowId>) {
    let mut enhance_tracks = Vec::new();
    let mut domain_workflows = Vec::new();
    let mut other_workflows = Vec::new();
    for &workflow in workflows {
        match workflow {
            WorkflowId::Harden => enhance_tracks.push(crate::enhance::Track::Harden),
            WorkflowId::Discover => enhance_tracks.push(crate::enhance::Track::Discover),
            WorkflowId::Untangle => enhance_tracks.push(crate::enhance::Track::Untangle),
            WorkflowId::Optimize => enhance_tracks.push(crate::enhance::Track::Optimize),
            WorkflowId::DataPrep
            | WorkflowId::TimeSeries
            | WorkflowId::FeatureEngineering
            | WorkflowId::Modeling
            | WorkflowId::MathOpt
            | WorkflowId::Dspy => domain_workflows.push(workflow),
            _ => other_workflows.push(workflow),
        }
    }
    (enhance_tracks, domain_workflows, other_workflows)
}

fn run_audit_workflows(
    paths: &[PathBuf],
    tree: Tree<'_>,
    top: Option<&Path>,
    commit: &str,
    workflows: &[WorkflowId],
) -> Result<Vec<(WorkflowId, AuditSurvey)>> {
    let (enhance_tracks, domain_workflows, other_workflows) = partition_audit_workflows(workflows);
    if enhance_tracks.len() + domain_workflows.len() < 2 {
        return workflows
            .par_iter()
            .map(|&workflow| {
                let result = run_static_workflow(workflow, paths, tree, top, commit)?;
                Ok((workflow, result))
            })
            .collect();
    }
    let need_history = enhance_tracks.contains(&crate::enhance::Track::Untangle);
    let need_all_langs = !enhance_tracks.is_empty();
    let (history, snapshot) = rayon::join(
        || {
            if need_history {
                top.map_or_else(crate::untangle::History::default, |repo| {
                    crate::untangle::History::read(repo, commit)
                })
            } else {
                crate::untangle::History::default()
            }
        },
        || {
            if need_all_langs {
                crate::ledger::survey_snapshot::SurveySnapshot::load(paths, tree, top, commit)
            } else {
                crate::ledger::survey_snapshot::SurveySnapshot::load_python(
                    paths, tree, top, commit,
                )
            }
        },
    );
    let snapshot = snapshot?;
    let parsed_roots: Vec<OnceLock<crate::syntax::Root>> =
        (0..snapshot.files.len()).map(|_| OnceLock::new()).collect();
    let ((enhance_res, domain_res), other_res) = rayon::join(
        || {
            rayon::join(
                || {
                    if enhance_tracks.is_empty() {
                        Ok(Vec::new())
                    } else {
                        crate::enhance::survey_tracks_on_snapshot(
                            paths,
                            tree,
                            &snapshot,
                            &history,
                            &enhance_tracks,
                        )
                    }
                },
                || {
                    domain_workflows
                        .par_iter()
                        .map(|&workflow| {
                            let result = run_domain_workflow_on_snapshot(
                                workflow,
                                paths,
                                tree,
                                &snapshot,
                                Some(&parsed_roots),
                            )?;
                            Ok((workflow, result))
                        })
                        .collect::<Result<Vec<(WorkflowId, AuditSurvey)>>>()
                },
            )
        },
        || {
            other_workflows
                .par_iter()
                .map(|&workflow| {
                    let result = run_static_workflow(workflow, paths, tree, top, commit)?;
                    Ok((workflow, result))
                })
                .collect::<Result<Vec<(WorkflowId, AuditSurvey)>>>()
        },
    );
    let mut by_workflow = BTreeMap::new();
    for (track, survey) in enhance_res? {
        by_workflow.insert(track.workflow(), survey);
    }
    for (workflow, survey) in domain_res? {
        by_workflow.insert(workflow, survey);
    }
    for (workflow, survey) in other_res? {
        by_workflow.insert(workflow, survey);
    }
    let mut ordered = Vec::with_capacity(workflows.len());
    for &workflow in workflows {
        if let Some(survey) = by_workflow.remove(&workflow) {
            ordered.push((workflow, survey));
        }
    }
    Ok(ordered)
}

fn summarize_issues(issues: &[Issue], tree: Tree<'_>) -> (Vec<IssueRecord>, SeverityCounts) {
    let mut records = Vec::with_capacity(issues.len());
    let mut counts = SeverityCounts {
        total: issues.len(),
        ..SeverityCounts::default()
    };
    for issue in issues {
        match issue.severity {
            Severity::Error => counts.errors += 1,
            Severity::Warning => counts.warnings += 1,
            Severity::Info => counts.info += 1,
            Severity::Hint => counts.hints += 1,
            Severity::Off => {}
        }
        let shown = tree.shown(&issue.file);
        let place = match issue.position {
            Some(Position { line, column }) => format!("{shown}:{line}:{column}"),
            None => shown.clone(),
        };
        records.push(IssueRecord {
            key: (shown, issue.id.to_string(), issue.message.clone()),
            severity: issue.severity,
            place,
        });
    }
    (records, counts)
}

fn run_domain_workflow_on_snapshot(
    workflow: WorkflowId,
    paths: &[PathBuf],
    tree: Tree<'_>,
    snapshot: &crate::ledger::survey_snapshot::SurveySnapshot,
    parsed_roots: Option<&crate::ledger::survey_engine::SharedParsedRoots>,
) -> Result<AuditSurvey> {
    match workflow {
        WorkflowId::DataPrep => {
            crate::data_prep::audit_survey_on_snapshot(paths, tree, snapshot, parsed_roots)
        }
        WorkflowId::TimeSeries => {
            crate::time_series::audit_survey_on_snapshot(paths, tree, snapshot, parsed_roots)
        }
        WorkflowId::FeatureEngineering => crate::feature_engineering::audit_survey_on_snapshot(
            paths,
            tree,
            snapshot,
            parsed_roots,
        ),
        WorkflowId::Modeling => {
            crate::modeling::audit_survey_on_snapshot(paths, tree, snapshot, parsed_roots)
        }
        WorkflowId::MathOpt => {
            crate::math_opt::audit_survey_on_snapshot(paths, tree, snapshot, parsed_roots)
        }
        WorkflowId::Dspy => {
            crate::dspy::audit_survey_on_snapshot(paths, tree, snapshot, parsed_roots)
        }
        _ => unreachable!("non-domain workflow dispatched to domain snapshot runner"),
    }
}

fn run_static_workflow(
    workflow: WorkflowId,
    paths: &[PathBuf],
    tree: Tree<'_>,
    top: Option<&Path>,
    commit: &str,
) -> Result<AuditSurvey> {
    match workflow {
        WorkflowId::Charts => crate::presentation::audit_survey(paths, tree, top, commit),
        WorkflowId::Tables => crate::presentation::audit_tables_survey(paths, tree, top, commit),
        WorkflowId::Views => crate::presentation::audit_views_survey(paths, tree, top, commit),
        WorkflowId::DataPrep => crate::data_prep::audit_survey(paths, tree, top, commit),
        WorkflowId::Discover => crate::discover::audit_survey(paths, tree, top, commit),
        WorkflowId::Dspy => crate::dspy::audit_survey(paths, tree, top, commit),
        WorkflowId::FeatureEngineering => {
            crate::feature_engineering::audit_survey(paths, tree, top, commit)
        }
        WorkflowId::Harden => crate::harden::audit_survey(paths, tree, top, commit),
        WorkflowId::Modeling => crate::modeling::audit_survey(paths, tree, top, commit),
        WorkflowId::MathOpt => crate::math_opt::audit_survey(paths, tree, top, commit),
        WorkflowId::Optimize => crate::optimize::audit_survey(paths, tree, top, commit),
        WorkflowId::TimeSeries => crate::time_series::audit_survey(paths, tree, top, commit),
        WorkflowId::Untangle => crate::untangle::audit_survey(paths, tree, top, commit),
    }
}

fn build_report(
    paths: &[PathBuf],
    current: TreeAudit,
    baseline: Option<(String, Option<TreeAudit>)>,
    mut debt: BTreeMap<WorkflowId, RecordedDebt>,
    doctor: Option<crate::doctor::DoctorAuditSummary>,
) -> AuditReport {
    let (since, base_issues, mut base_workflows) = match baseline {
        Some((commit, Some(base))) => (
            Some(commit),
            Some(base.issues),
            Some(
                base.workflows
                    .into_iter()
                    .collect::<BTreeMap<WorkflowId, AuditSurvey>>(),
            ),
        ),
        Some((commit, None)) => (Some(commit), Some(Vec::new()), Some(BTreeMap::new())),
        None => (None, None, None),
    };
    let mut regressions = Vec::new();
    let check = build_check_summary(
        &current.issues,
        current.severities,
        base_issues.as_deref(),
        &mut regressions,
    );
    let mut workflows = Vec::with_capacity(current.workflows.len());
    for (workflow, survey) in current.workflows {
        let base_survey = base_workflows
            .as_mut()
            .map(|map| map.remove(&workflow).unwrap_or_default());
        workflows.push(build_workflow_summary(
            workflow,
            &survey,
            base_survey.as_ref(),
            debt.remove(&workflow),
            &mut regressions,
        ));
    }
    let totals = aggregate_totals(&check, &workflows, since.as_deref());
    let regression = if since.is_some() {
        totals.new_check_issues.unwrap_or(0) > 0 || totals.new_workflow_findings.unwrap_or(0) > 0
    } else {
        check.errors > 0
    };
    let doctor_new_waivers = doctor.as_ref().map_or(0, |d| d.new_accepted_waivers);
    let doctor_blocking = doctor
        .as_ref()
        .is_some_and(crate::doctor::DoctorAuditSummary::has_blocking);
    let debt_increased = totals.new_accepted_findings > 0
        || totals.new_accepted_checklist > 0
        || doctor_new_waivers > 0;
    let strict_clean = check.errors == 0
        && check.warnings == 0
        && totals.workflow_findings == 0
        && totals.open_fixes == 0
        && !doctor_blocking
        && !debt_increased;
    AuditReport {
        schema_version: 1,
        paths: paths
            .iter()
            .map(|path| path.display().to_string())
            .collect(),
        since,
        check,
        workflows,
        regressions,
        doctor,
        totals,
        regression,
        debt_increased,
        strict_clean,
        next: None,
    }
}

fn build_check_summary(
    current: &[IssueRecord],
    counts: SeverityCounts,
    baseline: Option<&[IssueRecord]>,
    regressions: &mut Vec<AuditRegression>,
) -> CheckSummary {
    let (was, fresh, resolved) = if let Some(before) = baseline {
        let (added, gone, new_records) = diff_issue_records(before, current);
        for record in new_records {
            regressions.push(AuditRegression {
                source: "check".to_owned(),
                kind: record.key.1.clone(),
                place: record.place.clone(),
                message: record.key.2.clone(),
            });
        }
        (Some(before.len()), Some(added), Some(gone))
    } else {
        for record in current
            .iter()
            .filter(|record| record.severity == Severity::Error)
        {
            regressions.push(AuditRegression {
                source: "check".to_owned(),
                kind: record.key.1.clone(),
                place: record.place.clone(),
                message: record.key.2.clone(),
            });
        }
        (None, None, None)
    };
    CheckSummary {
        total: counts.total,
        errors: counts.errors,
        warnings: counts.warnings,
        info: counts.info,
        hints: counts.hints,
        was,
        fresh,
        resolved,
    }
}

fn diff_issue_records<'a>(
    before: &[IssueRecord],
    current: &'a [IssueRecord],
) -> (usize, usize, Vec<&'a IssueRecord>) {
    let mut remaining_before: BTreeMap<&IssueKey, usize> = BTreeMap::new();
    for record in before {
        *remaining_before.entry(&record.key).or_default() += 1;
    }
    let mut new_records = Vec::new();
    for record in current {
        if let Some(count) = remaining_before.get_mut(&record.key)
            && *count > 0
        {
            *count -= 1;
        } else {
            new_records.push(record);
        }
    }
    let resolved = remaining_before.values().sum();
    (new_records.len(), resolved, new_records)
}

fn build_workflow_summary(
    workflow: WorkflowId,
    current: &AuditSurvey,
    baseline: Option<&AuditSurvey>,
    debt: Option<RecordedDebt>,
    regressions: &mut Vec<AuditRegression>,
) -> WorkflowSummary {
    let mut by_kind: BTreeMap<String, usize> = BTreeMap::new();
    for finding in &current.findings {
        *by_kind.entry(finding.kind.clone()).or_default() += 1;
    }
    let (was, fresh, resolved) = match baseline {
        Some(before) => {
            let had: HashSet<&str> = before.findings.iter().map(|f| f.id.as_str()).collect();
            let has: HashSet<&str> = current.findings.iter().map(|f| f.id.as_str()).collect();
            let mut added = 0;
            for finding in &current.findings {
                if !had.contains(finding.id.as_str()) {
                    added += 1;
                    regressions.push(AuditRegression {
                        source: workflow.as_str().to_owned(),
                        kind: finding.kind.clone(),
                        place: finding.place.clone(),
                        message: finding.evidence.clone(),
                    });
                }
            }
            let gone = before
                .findings
                .iter()
                .filter(|f| !has.contains(f.id.as_str()))
                .count();
            (Some(before.findings.len()), Some(added), Some(gone))
        }
        None => (None, None, None),
    };
    WorkflowSummary {
        workflow,
        findings: current.findings.len(),
        checklist_items: current.checklist_items,
        was,
        fresh,
        resolved,
        by_kind,
        debt,
    }
}

fn aggregate_totals(
    check: &CheckSummary,
    workflows: &[WorkflowSummary],
    since: Option<&str>,
) -> AuditTotals {
    let workflow_findings = workflows.iter().map(|w| w.findings).sum();
    let checklist_items = workflows.iter().map(|w| w.checklist_items).sum();
    let debt = workflows
        .iter()
        .filter_map(|workflow| workflow.debt.as_ref());
    let (new_workflow_findings, resolved_workflow_findings) = if since.is_some() {
        (
            Some(workflows.iter().filter_map(|w| w.fresh).sum()),
            Some(workflows.iter().filter_map(|w| w.resolved).sum()),
        )
    } else {
        (None, None)
    };
    AuditTotals {
        check_issues: check.total,
        workflow_findings,
        checklist_items,
        new_check_issues: check.fresh,
        resolved_check_issues: check.resolved,
        new_workflow_findings,
        resolved_workflow_findings,
        accepted_findings: debt.clone().map(|d| d.accepted_findings).sum(),
        accepted_checklist: debt.clone().map(|d| d.accepted_checklist).sum(),
        new_accepted_findings: debt.clone().map(|d| d.new_accepted_findings).sum(),
        new_accepted_checklist: debt.clone().map(|d| d.new_accepted_checklist).sum(),
        open_fixes: debt.map(|d| d.open_fixes).sum(),
    }
}

fn format_text(report: &AuditReport) -> String {
    let mut out = String::new();
    match &report.since {
        Some(commit) => {
            let _ = writeln!(
                out,
                "xpd audit ({}) since {commit}",
                report.paths.join(", ")
            );
        }
        None => {
            let _ = writeln!(out, "xpd audit ({})", report.paths.join(", "));
        }
    }
    let check_delta = format_delta(report.check.was, report.check.fresh, report.check.resolved);
    let _ = writeln!(
        out,
        "  check: {} issues ({} error, {} warning, {} info, {} hint){check_delta}",
        report.check.total,
        report.check.errors,
        report.check.warnings,
        report.check.info,
        report.check.hints
    );
    for workflow in &report.workflows {
        let delta = format_delta(workflow.was, workflow.fresh, workflow.resolved);
        let debt_note = workflow.debt.as_ref().map_or_else(String::new, |debt| {
            format!(
                " [ledger: {}, {} accepted findings{}, {} checklist exceptions{}, {} open fixes]",
                debt.status,
                debt.accepted_findings,
                new_debt_note(debt.new_accepted_findings),
                debt.accepted_checklist,
                new_debt_note(debt.new_accepted_checklist),
                debt.open_fixes
            )
        });
        let kinds_note = if workflow.by_kind.is_empty() {
            String::new()
        } else {
            let parts: Vec<String> = workflow
                .by_kind
                .iter()
                .take(5)
                .map(|(kind, count)| format!("{kind}: {count}"))
                .collect();
            let more = workflow.by_kind.len().saturating_sub(5);
            if more > 0 {
                format!(" [{} + {more} more]", parts.join(", "))
            } else {
                format!(" [{}]", parts.join(", "))
            }
        };
        let _ = writeln!(
            out,
            "  {}: {} findings{kinds_note}, {} checklist items{delta}{debt_note}",
            workflow.workflow.as_str(),
            workflow.findings,
            workflow.checklist_items
        );
    }
    if !report.regressions.is_empty() {
        let heading = if report.since.is_some() {
            "Regressions"
        } else {
            "Blocking errors"
        };
        let _ = writeln!(out, "{heading}: {}", report.regressions.len());
        for item in report.regressions.iter().take(MAX_TEXT_REGRESSIONS) {
            let _ = writeln!(
                out,
                "  [{} / {}] {}  {}",
                item.source, item.kind, item.place, item.message
            );
        }
        if report.regressions.len() > MAX_TEXT_REGRESSIONS {
            let _ = writeln!(
                out,
                "  and {} more (use --format json for the full list)",
                report.regressions.len() - MAX_TEXT_REGRESSIONS
            );
        }
    }
    append_doctor_and_totals(&mut out, report);
    out
}

fn append_doctor_and_totals(out: &mut String, report: &AuditReport) {
    if let Some(doc) = &report.doctor {
        let _ = writeln!(
            out,
            "Doctor: {} blocking changes, {} conflicts, {} waivers{}",
            doc.blocking_changes,
            doc.blocking_conflicts,
            doc.accepted_waivers,
            new_debt_note(doc.new_accepted_waivers)
        );
    }
    let totals = &report.totals;
    let _ = writeln!(
        out,
        "Totals: {} check issues, {} workflow findings, {} checklist items, {} accepted debt items{}",
        totals.check_issues,
        totals.workflow_findings,
        totals.checklist_items,
        totals.accepted_findings + totals.accepted_checklist,
        new_debt_note(totals.new_accepted_findings + totals.new_accepted_checklist)
    );
    match &report.next {
        Some(step) => {
            let _ = writeln!(out, "Next: {}", step.command);
            let _ = writeln!(out, "Then: {}", step.then);
        }
        None => {
            let _ = writeln!(out, "Next: nothing. The audit is clean.");
        }
    }
}

fn new_debt_note(count: usize) -> String {
    if count > 0 {
        format!(" (+{count} new)")
    } else {
        String::new()
    }
}

fn format_delta(was: Option<usize>, fresh: Option<usize>, resolved: Option<usize>) -> String {
    match (was, fresh, resolved) {
        (Some(was), Some(fresh), Some(resolved)) => {
            format!(" (was {was}, +{fresh} new, -{resolved} resolved)")
        }
        _ => String::new(),
    }
}
