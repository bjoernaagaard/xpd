//! Read-only static audit mode for `xpd audit` and `xpd check --audit`, aggregating
//! `xpd check` diagnostics and `--since` git regression deltas without executing project code.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result};
use schemars::JsonSchema;
use serde::Serialize;

use crate::git;
use crate::output::Format;
use crate::repo_tree::{self, Tree};
use crate::report::{Issue, Position};
use crate::service::Session;
use crate::severity::Severity;
use crate::venv::Venv;

mod next_step;

/// Maximum regression entries printed inline in text mode.
const MAX_TEXT_REGRESSIONS: usize = 20;

/// Options controlling read-only static audit mode.
#[derive(Debug)]
pub(crate) struct AuditOptions {
    pub(crate) paths: Vec<PathBuf>,
    pub(crate) since: Option<String>,
    pub(crate) fail_on_regression: bool,
    pub(crate) strict_clean: bool,
}

/// Summary of `xpd check` diagnostics for an audit run.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct CheckSummary {
    pub(crate) total: usize,
    pub(crate) errors: usize,
    pub(crate) warnings: usize,
    pub(crate) info: usize,
    pub(crate) hints: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) was: Option<usize>,
    #[serde(rename = "new", skip_serializing_if = "Option::is_none")]
    pub(crate) fresh: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) resolved: Option<usize>,
    /// Errors and warnings that carry only a fix plan, which `xpd plan` lists.
    #[serde(skip)]
    pub(crate) plan_only: usize,
}

/// One newly introduced issue (or blocking `check` error without `--since`).
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub(crate) struct AuditRegression {
    pub(crate) source: String,
    pub(crate) kind: String,
    pub(crate) place: String,
    pub(crate) message: String,
}

/// Aggregate totals across audited static checks.
#[derive(Debug, Serialize, JsonSchema)]
#[expect(
    clippy::struct_field_names,
    reason = "JSON schema preserves check_issues field names"
)]
pub(crate) struct AuditTotals {
    pub(crate) check_issues: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) new_check_issues: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) resolved_check_issues: Option<usize>,
}

/// Complete JSON report emitted by `xpd audit --format json` and `xpd check --audit --format json`.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct AuditReport {
    pub(crate) schema_version: u32,
    pub(crate) paths: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) since: Option<String>,
    pub(crate) check: CheckSummary,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) regressions: Vec<AuditRegression>,
    pub(crate) totals: AuditTotals,
    pub(crate) regression: bool,
    pub(crate) strict_clean: bool,
    pub(crate) next: Option<next_step::NextStep>,
}

/// Snapshot of `check` issues at one tree.
struct TreeAudit {
    issues: Vec<IssueRecord>,
    severities: SeverityCounts,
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
    plan_only: usize,
}

/// Target surface for `AuditReport::next` step formatting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NextStepSurface {
    Cli,
    Mcp,
}

impl Session {
    /// Counts the issues in the paths of `options`, and compares them with the commit `since`.
    /// An audit reads every rule of the project that holds the paths, whatever the session names.
    pub(crate) fn audit(
        &self,
        options: &AuditOptions,
        surface: NextStepSurface,
    ) -> Result<AuditReport> {
        let root = self.root.as_path();
        let resolved: Vec<PathBuf> = options.paths.iter().map(|path| root.join(path)).collect();
        let first_path = resolved.first().map_or(root, PathBuf::as_path);
        let top = repo_tree::git_repository(first_path);
        let shown_from = match surface {
            NextStepSurface::Mcp => Some(root),
            NextStepSurface::Cli => None,
        };
        let current_tree = Tree {
            top: top.as_deref(),
            shown_from,
        };
        let current_root = rules_workspace_root(&resolved, current_tree);
        let venv = Venv::find_from(&current_root);
        let current = run_tree_audit(&resolved, current_tree, venv.as_ref(), &current_root)?;
        let baseline = match &options.since {
            Some(commit) => {
                let repo = top.as_deref().with_context(|| {
                    format!(
                        "{} is in no git repository, which --since needs",
                        first_path.display()
                    )
                })?;
                let snapshot = at_commit(&resolved, root, repo, commit, |paths, tree| {
                    run_tree_audit(paths, tree, venv.as_ref(), &current_root)
                })?;
                Some((commit.clone(), snapshot))
            }
            None => None,
        };
        let mut report = build_report(&options.paths, &current, baseline);
        report.next = match surface {
            NextStepSurface::Mcp => next_step::mcp_next_step(&report),
            NextStepSurface::Cli => next_step::next_step(&report),
        };
        Ok(report)
    }
}

impl AuditOptions {
    /// Runs the read-only static audit and prints text or JSON output.
    pub(crate) fn run(self, format: Format) -> Result<ExitCode> {
        let session = Session::new(std::env::current_dir()?);
        let report = session.audit(&self, NextStepSurface::Cli)?;
        match format {
            Format::Json => println!("{}", serde_json::to_string(&report)?),
            Format::Text => print!("{}", format_text(&report)),
        }
        if (self.fail_on_regression && report.regression)
            || (self.strict_clean && !report.strict_clean)
        {
            Ok(ExitCode::from(1))
        } else {
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn rules_workspace_root(paths: &[PathBuf], tree: Tree<'_>) -> PathBuf {
    tree.top
        .map(Path::to_path_buf)
        .or_else(|| {
            let first = paths.first()?;
            let absolute = fs::canonicalize(first).ok()?;
            Some(if absolute.is_dir() {
                absolute
            } else {
                absolute.parent().unwrap_or(&absolute).to_path_buf()
            })
        })
        .unwrap_or_else(|| PathBuf::from("."))
}

fn at_commit<T>(
    paths: &[PathBuf],
    root: &Path,
    top: &Path,
    commit: &str,
    survey: impl FnOnce(&[PathBuf], Tree<'_>) -> Result<T>,
) -> Result<Option<T>> {
    let resolved = git::output(
        top,
        &["rev-parse", "--verify", &format!("{commit}^{{commit}}")],
    )
    .with_context(|| format!("{commit} names no commit"))?;
    let resolved = resolved.trim();
    let scratch = tempfile::Builder::new().prefix("xpd-audit-").tempdir()?;
    let tree = scratch.path().join("tree");
    fs::create_dir(&tree).with_context(|| format!("cannot create {}", tree.display()))?;
    let initialized = std::process::Command::new("git")
        .current_dir(&tree)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_INDEX_FILE")
        .args(["init", "--quiet", "--template="])
        .output()
        .context("cannot initialize audit snapshot")?;
    if !initialized.status.success() {
        anyhow::bail!(
            "cannot initialize audit snapshot: {}",
            String::from_utf8_lossy(&initialized.stderr)
        );
    }
    let index = scratch.path().join("index");
    let env: [(&str, &OsStr); 1] = [("GIT_INDEX_FILE", index.as_os_str())];
    git::output_with(top, &["read-tree", resolved], &env)?;
    let prefix = format!("--prefix={}/", tree.display());
    git::output_with(top, &["checkout-index", "--all", &prefix], &env)?;
    let then: Vec<PathBuf> = paths
        .iter()
        .filter_map(|path| {
            let below = fs::canonicalize(path).ok()?;
            Some(tree.join(below.strip_prefix(top).ok()?))
        })
        .filter(|path| path.exists())
        .collect();
    if then.is_empty() {
        return Ok(None);
    }
    let here = fs::canonicalize(root).ok();
    let shown_from = here
        .as_deref()
        .and_then(|here| here.strip_prefix(top).ok())
        .map_or_else(|| tree.clone(), |below| tree.join(below));
    let files = Tree {
        top: Some(&tree),
        shown_from: Some(&shown_from),
    };
    survey(&then, files).map(Some)
}

fn run_tree_audit(
    paths: &[PathBuf],
    tree: Tree<'_>,
    venv: Option<&Venv>,
    venv_origin: &Path,
) -> Result<TreeAudit> {
    let checked = Session::new(rules_workspace_root(paths, tree))
        .with_venv(venv.cloned(), venv_origin.to_path_buf())
        .check(paths)?;
    let (issues, severities) = summarize_issues(&checked.report.issues, tree);
    Ok(TreeAudit { issues, severities })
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
        if matches!(issue.severity, Severity::Error | Severity::Warning)
            && issue.fix.is_none()
            && issue.fix_plan.is_some()
        {
            counts.plan_only += 1;
        }
        let shown = tree.shown(&issue.file);
        let place = match issue.position {
            Some(Position { line, column }) => format!("{shown}:{line}:{column}"),
            None => shown.clone(),
        };
        records.push(IssueRecord {
            key: (
                tree.tracked(&issue.file).unwrap_or(shown),
                issue.id.to_string(),
                issue.message.clone(),
            ),
            severity: issue.severity,
            place,
        });
    }
    (records, counts)
}

fn build_report(
    paths: &[PathBuf],
    current: &TreeAudit,
    baseline: Option<(String, Option<TreeAudit>)>,
) -> AuditReport {
    let (since, base_issues) = match baseline {
        Some((commit, Some(base))) => (Some(commit), Some(base.issues)),
        Some((commit, None)) => (Some(commit), Some(Vec::new())),
        None => (None, None),
    };
    let mut regressions = Vec::new();
    let check = build_check_summary(
        &current.issues,
        current.severities,
        base_issues.as_deref(),
        &mut regressions,
    );
    let totals = AuditTotals {
        check_issues: check.total,
        new_check_issues: check.fresh,
        resolved_check_issues: check.resolved,
    };
    let regression = if since.is_some() {
        totals.new_check_issues.unwrap_or(0) > 0
    } else {
        check.errors > 0
    };
    let strict_clean = check.errors == 0 && check.warnings == 0;
    AuditReport {
        schema_version: 1,
        paths: paths
            .iter()
            .map(|path| path.display().to_string())
            .collect(),
        since,
        check,
        regressions,
        totals,
        regression,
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
        plan_only: counts.plan_only,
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
    let _ = writeln!(out, "Totals: {} check issues", report.totals.check_issues);
    match &report.next {
        Some(step) => {
            let _ = writeln!(out, "Next: {}", step.command);
            let _ = writeln!(out, "Then: {}", step.then);
        }
        None => {
            let _ = writeln!(out, "Next: nothing. The audit is clean.");
        }
    }
    out
}

fn format_delta(was: Option<usize>, fresh: Option<usize>, resolved: Option<usize>) -> String {
    match (was, fresh, resolved) {
        (Some(was), Some(fresh), Some(resolved)) => {
            format!(" (was {was}, +{fresh} new, -{resolved} resolved)")
        }
        _ => String::new(),
    }
}
