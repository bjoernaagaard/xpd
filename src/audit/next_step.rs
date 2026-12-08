//! The one command `xpd audit` tells an agent to run next, so a full cleanup is a fixed loop.

use serde::Serialize;

use super::AuditReport;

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
}

fn check_step(report: &AuditReport, paths: &str) -> Option<NextStep> {
    let blocking = report.check.errors + report.check.warnings;
    if blocking == 0 {
        return None;
    }
    if report.check.plan_only == blocking {
        return Some(plan_step(paths));
    }
    Some(NextStep::new(
        format!("xpd check {paths} --fail-on warning --format json"),
        format!(
            "Fix every error and warning it lists. Run `xpd fix {paths}` (or add `--unsafe`, \
             or run `xpd plan {paths}` and `xpd apply-plan`) for automatic fixes. \
             Keep a warning only when the code is right as written, with `# ast-grep-ignore: <pack>/<rule>` \
             on the line above. Then run `xpd audit {paths} --strict-clean --format json` again."
        ),
    ))
}

/// Every finding left carries only a fix plan, so the next command lists the plans themselves.
fn plan_step(paths: &str) -> NextStep {
    NextStep::new(
        format!("xpd plan {paths} --format json"),
        format!(
            "Each plan names its rule, place, holes, evidence and candidates. Fill every hole: \
             pick a candidate, or write the code a `refactor-brief` asks for so that its \
             `verify` command passes. Save the answers as \
             `{{\"answers\": [{{\"plan_id\": ..., \"file_sha256\": ..., \"params\": {{...}}}}]}}` \
             and run `xpd apply-plan <answers.json> {paths}`. Keep a finding only when the code is \
             right as written, with `# ast-grep-ignore: <pack>/<rule>` on the line above. Then run \
             `xpd audit {paths} --strict-clean --format json` again."
        ),
    )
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
