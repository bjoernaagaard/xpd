//! The one command `xpd check --audit` tells an agent to run next, so a full cleanup is a fixed loop.

use serde::Serialize;

use super::{AuditReport, WorkflowSummary};

/// The single next command of the audit loop and what to do with its output.
#[derive(Debug, Serialize)]
pub(super) struct NextStep {
    pub(super) command: String,
    pub(super) then: String,
}

impl NextStep {
    fn new(command: String, then: String) -> Self {
        Self { command, then }
    }
}

/// Picks the first unmet gate in loop order, or `None` when the audit is strict clean.
pub(super) fn next_step(report: &AuditReport) -> Option<NextStep> {
    let paths = shell_words(&report.paths);
    check_step(report, &paths)
        .or_else(|| open_fix_step(report, &paths))
        .or_else(|| new_debt_step(report, &paths))
        .or_else(|| findings_step(report, &paths))
}

fn check_step(report: &AuditReport, paths: &str) -> Option<NextStep> {
    if report.check.errors + report.check.warnings == 0 {
        return None;
    }
    Some(NextStep::new(
        format!("xpd check {paths} --fail-on warning --format json"),
        format!(
            "Fix every error and warning it lists. Run `xpd check {paths} --fix` (or add `--unsafe-fixes`, \
             or run `xpd check {paths} --plan` and `--apply-plan`) for automatic fixes. \
             Keep a warning only when the code is right as written, with `# ast-grep-ignore: <pack>/<rule>` \
             on the line above. Then run `xpd check {paths} --strict-clean --format json` again."
        ),
    ))
}

fn open_fix_step(report: &AuditReport, paths: &str) -> Option<NextStep> {
    let workflow = ordered(&report.workflows)
        .find(|w| w.debt.as_ref().is_some_and(|debt| debt.open_fixes > 0))?;
    let cli = workflow.workflow.cli_path();
    Some(NextStep::new(
        format!("xpd {cli} status --format json"),
        format!(
            "Gate or drop each open fix, run `xpd {cli} finish`, then run `xpd check {paths} --strict-clean --format json` again."
        ),
    ))
}

fn new_debt_step(report: &AuditReport, paths: &str) -> Option<NextStep> {
    let workflow = ordered(&report.workflows).find(|w| {
        w.debt
            .as_ref()
            .is_some_and(|debt| debt.new_accepted_findings + debt.new_accepted_checklist > 0)
    })?;
    let cli = workflow.workflow.cli_path();
    Some(NextStep::new(
        format!("xpd {cli} status --format json"),
        format!(
            "Fix each newly accepted item, or ask the user to approve keeping it. Then run `xpd check {paths} --strict-clean --format json` again."
        ),
    ))
}

fn findings_step(report: &AuditReport, paths: &str) -> Option<NextStep> {
    let workflow = ordered(&report.workflows).find(|w| w.findings > 0)?;
    let cli = workflow.workflow.cli_path();
    let running = workflow
        .debt
        .as_ref()
        .is_some_and(|debt| debt.status == "running");
    let command = if running {
        format!("xpd {cli} {paths} --limit 0 --format json")
    } else {
        format!("xpd {cli} start {paths}")
    };
    Some(NextStep::new(
        command,
        format!(
            "List every finding with `xpd {cli} {paths} --limit 0 --format json`. Plan, fix and gate each one, \
             run `xpd {cli} finish`, then run `xpd check {paths} --strict-clean --format json` again."
        ),
    ))
}

/// Selected workflows in report order.
fn ordered(workflows: &[WorkflowSummary]) -> impl Iterator<Item = &WorkflowSummary> {
    workflows.iter()
}

fn shell_words(words: &[String]) -> String {
    words
        .iter()
        .map(|word| shell_word(word))
        .collect::<Vec<_>>()
        .join(" ")
}

fn shell_word(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-+=:@,".contains(c));
    if plain {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}
