//! Stable issue fingerprints and JSON reports for static audits.

use std::collections::BTreeMap;
use std::path::PathBuf;

use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;
use xpd_wire::Severity;

/// The single next step of the audit loop and what to do with its output.
#[derive(Debug, Serialize, JsonSchema)]
pub struct NextStep {
    pub command: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arguments: Option<Value>,
    pub then: String,
}

/// Summary of `xpd check` diagnostics for an audit run.
#[derive(Debug, Serialize, JsonSchema)]
pub struct CheckSummary {
    pub total: usize,
    pub errors: usize,
    pub warnings: usize,
    pub info: usize,
    pub hints: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub was: Option<usize>,
    #[serde(rename = "new", skip_serializing_if = "Option::is_none")]
    pub fresh: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved: Option<usize>,
    /// Errors and warnings that carry only a fix plan, which `xpd plan` lists.
    #[serde(skip)]
    pub plan_only: usize,
}

/// One newly introduced issue (or blocking `check` error without `--since`).
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct AuditRegression {
    pub source: String,
    pub kind: String,
    pub place: String,
    pub message: String,
}

/// Aggregate totals across audited static checks.
#[derive(Debug, Serialize, JsonSchema)]
pub struct AuditTotals {
    #[serde(rename = "check_issues")]
    pub total: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_check_issues: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_check_issues: Option<usize>,
}

/// Complete JSON report emitted by `xpd audit --format json` and `xpd check --audit --format json`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct AuditReport {
    pub schema_version: u32,
    pub paths: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    pub check: CheckSummary,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub regressions: Vec<AuditRegression>,
    pub totals: AuditTotals,
    pub regression: bool,
    pub strict_clean: bool,
    pub next: Option<NextStep>,
}

/// Stable fingerprint for comparing `xpd check` issues across commits.
pub type IssueKey = (String, String, String);

/// Captured `xpd check` issue with its fingerprint, severity, and display place.
#[derive(Debug, Clone, Serialize)]
pub struct IssueRecord {
    pub plan_only: bool,
    pub key: IssueKey,
    pub severity: Severity,
    pub place: String,
}

/// Severity tally for a single `xpd check` pass.
#[derive(Debug, Default, Clone, Copy, Serialize)]
pub struct SeverityCounts {
    pub total: usize,
    pub errors: usize,
    pub warnings: usize,
    pub info: usize,
    pub hints: usize,
    pub plan_only: usize,
}

pub fn summarize_records(records: &[IssueRecord]) -> SeverityCounts {
    let mut counts = SeverityCounts {
        total: records.len(),
        ..SeverityCounts::default()
    };
    for record in records {
        match record.severity {
            Severity::Error => counts.errors += 1,
            Severity::Warning => counts.warnings += 1,
            Severity::Info => counts.info += 1,
            Severity::Hint => counts.hints += 1,
            Severity::Off => {}
        }
        if record.plan_only && matches!(record.severity, Severity::Error | Severity::Warning) {
            counts.plan_only += 1;
        }
    }
    counts
}

pub fn build_report(
    paths: &[PathBuf],
    current: &[IssueRecord],
    baseline: Option<(&str, &[IssueRecord])>,
) -> AuditReport {
    let since = baseline.map(|(commit, _)| commit.to_owned());
    let mut regressions = Vec::new();
    let check = build_check_summary(
        current,
        summarize_records(current),
        baseline.map(|(_, records)| records),
        &mut regressions,
    );
    let totals = AuditTotals {
        total: check.total,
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
    let (was, fresh, resolved, added) = if let Some(before) = baseline {
        let (added, gone, new_records) = diff_issue_records(before, current);
        (Some(before.len()), Some(added), Some(gone), new_records)
    } else {
        let errors = current
            .iter()
            .filter(|record| record.severity == Severity::Error)
            .collect();
        (None, None, None, errors)
    };
    regressions.extend(added.into_iter().map(|record| AuditRegression {
        source: "check".to_owned(),
        kind: record.key.1.clone(),
        place: record.place.clone(),
        message: record.key.2.clone(),
    }));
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

pub fn diff_issue_records<'a>(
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
