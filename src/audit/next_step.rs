//! The one command or MCP tool call `xpd audit` tells an agent to run next, so a full cleanup is a fixed loop.

use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{Value, json};

use super::AuditReport;

/// The single next step of the audit loop and what to do with its output.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct NextStep {
    pub(crate) command: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) tool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) arguments: Option<Value>,
    pub(crate) then: String,
}

impl NextStep {
    fn cli(command: String, then: String) -> Self {
        Self {
            command,
            tool: None,
            arguments: None,
            then,
        }
    }

    fn mcp(command: String, tool: &str, arguments: Value, then: String) -> Self {
        Self {
            command,
            tool: Some(tool.to_owned()),
            arguments: Some(arguments),
            then,
        }
    }
}

/// Picks the first unmet gate in loop order for CLI output, or `None` when strict clean.
pub(super) fn next_step(report: &AuditReport) -> Option<NextStep> {
    let paths = shell_words(&report.paths);
    check_step(report, &paths)
}

/// Picks the first unmet gate in loop order with MCP tool routing hints, or `None` when strict clean.
pub(super) fn mcp_next_step(report: &AuditReport) -> Option<NextStep> {
    let blocking = report.check.errors + report.check.warnings;
    if blocking == 0 {
        return None;
    }
    let paths = shell_words(&report.paths);
    if report.check.plan_only == blocking {
        return Some(NextStep::mcp(
            format!("uvx xpd@latest plan {paths} --format json"),
            "fix_plan",
            json!({"paths": report.paths}),
            "Each plan names its rule, place, holes, evidence, and candidates. Fill every hole \
             (set `confirm_delete: true` only for deliberate deletion plans) and call \
             `fix_apply_plan`, or apply `refactor-brief` changes directly. Keep a finding only \
             when the code is right as written with `# ast-grep-ignore: <pack>/<rule>` above it. \
             Then call `audit` with `strict_clean: true` again."
                .to_owned(),
        ));
    }
    Some(NextStep::mcp(
        format!("uvx xpd@latest check {paths} --fail-on warning --format json"),
        "check",
        json!({"paths": report.paths, "severity": "warning"}),
        "Fix every error and warning returned. Call `fix` (with `unsafe_fixes: true` after \
         reviewing diffs) for automatic rewrites, or `fix_plan` then `fix_apply_plan` for \
         plan-only findings. Keep a warning only when the code is right as written with \
         `# ast-grep-ignore: <pack>/<rule>` above it. Then call `audit` with `strict_clean: true` \
         again."
            .to_owned(),
    ))
}

fn check_step(report: &AuditReport, paths: &str) -> Option<NextStep> {
    let blocking = report.check.errors + report.check.warnings;
    if blocking == 0 {
        return None;
    }
    if report.check.plan_only == blocking {
        return Some(plan_step(paths));
    }
    Some(NextStep::cli(
        format!("uvx xpd@latest check {paths} --fail-on warning --format json"),
        format!(
            "Fix every error and warning it lists. Run `uvx xpd@latest fix {paths}` (or add `--unsafe`, \
             or run `uvx xpd@latest plan {paths}` and `uvx xpd@latest apply-plan`) for automatic fixes. \
             Keep a warning only when the code is right as written, with `# ast-grep-ignore: <pack>/<rule>` \
             on the line above. Then run `uvx xpd@latest audit {paths} --strict-clean --format json` again."
        ),
    ))
}

/// Every finding left carries only a fix plan, so the next command lists the plans themselves.
fn plan_step(paths: &str) -> NextStep {
    NextStep::cli(
        format!("uvx xpd@latest plan {paths} --format json"),
        format!(
            "Each plan names its rule, place, holes, evidence and candidates. Fill every hole: \
             pick a candidate, or write the code a `refactor-brief` asks for so that its \
             `verify` command passes. Save the answers as \
             `{{\"answers\": [{{\"plan_id\": ..., \"file_sha256\": ..., \"params\": {{...}}}}]}}` \
             and run `uvx xpd@latest apply-plan <answers.json> {paths}`. Keep a finding only when the code is \
             right as written, with `# ast-grep-ignore: <pack>/<rule>` on the line above. Then run \
             `uvx xpd@latest audit {paths} --strict-clean --format json` again."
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
