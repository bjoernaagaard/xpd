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
    if report.check.errors + report.check.warnings == 0 {
        return None;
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
