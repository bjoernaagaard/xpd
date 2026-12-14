//! The findings of one lint run, and how `check` prints them.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::severity::Severity;
use annotate_snippets::renderer::DecorStyle;
use annotate_snippets::{AnnotationKind, Level, Renderer, Snippet};
use anstyle::{AnsiColor, Style};
use clap::ValueEnum;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::category::RuleCategory;
use crate::fix_safety::Applicability;
use crate::rule_id::RuleId;

/// Where in a file an issue starts. Lines and columns count from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct Position {
    pub(crate) line: usize,
    pub(crate) column: usize,
}

/// One secondary file location related to an [`Issue`], such as the other modules in an import cycle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RelatedLocation {
    pub(crate) file: PathBuf,
    pub(crate) position: Option<Position>,
    pub(crate) message: String,
}

/// Controls ANSI color and rich source-snippet rendering for text diagnostics.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub(crate) enum ColorChoice {
    #[default]
    Auto,
    Always,
    Never,
}

/// One thing a rule or a package check found.
#[derive(Debug, Clone)]
pub(crate) struct Issue {
    pub(crate) id: RuleId,
    pub(crate) category: RuleCategory,
    pub(crate) file: PathBuf,
    /// `None` for an issue about the project as a whole, such as a missing package.
    pub(crate) position: Option<Position>,
    /// Byte span in `file` for rich source-snippet rendering.
    pub(crate) primary_span: Option<Range<usize>>,
    pub(crate) severity: Severity,
    pub(crate) message: String,
    /// `None` when the rule has no fix.
    pub(crate) fix: Option<Applicability>,
    /// Typed-hole fix plan kind when the rule declares `metadata.fixPlan`.
    pub(crate) fix_plan: Option<crate::fix_spec::FixPlanKind>,
    pub(crate) help: Option<String>,
    /// Secondary locations referenced by multi-place rules.
    pub(crate) related: Vec<RelatedLocation>,
    /// Structured symbol or keyword name attached by workspace analyzers for codemod execution.
    pub(crate) symbol: Option<String>,
}

impl Issue {
    fn fixable(&self, allowed: Applicability) -> bool {
        self.fix.is_some_and(|fix| fix <= allowed)
    }

    /// Whether the issue has no direct fix and a fix plan that `--plan` emits.
    fn planned(&self) -> bool {
        self.fix.is_none() && self.fix_plan.is_some()
    }

    /// `[*]` for an issue that `--fix` fixes at the `allowed` level, `[plan]` for one that only
    /// `--plan` and `--apply-plan` fix.
    fn badge(&self, allowed: Applicability) -> &'static str {
        if self.fixable(allowed) {
            " [*]"
        } else if self.planned() {
            " [plan]"
        } else {
            ""
        }
    }

    /// One line per issue, with the mark of [`Issue::badge`].
    pub(crate) fn line(&self, allowed: Applicability) -> String {
        let place = match self.position {
            Some(Position { line, column }) => format!("{}:{line}:{column}", self.file.display()),
            None => self.file.display().to_string(),
        };
        let mark = self.badge(allowed);
        format!(
            "{place}: {} [{}]{mark} {}",
            self.severity, self.id, self.message
        )
    }

    fn to_json(&self) -> Value {
        let mut obj = json!({
            "package": self.id.package(),
            "rule": self.id.name(),
            "file": self.file.display().to_string(),
            "line": self.position.map(|at| at.line),
            "column": self.position.map(|at| at.column),
            "severity": self.severity.as_str(),
            "message": self.message,
            "fix": self.fix.map(Applicability::as_str),
        });
        if let Some(plan) = self.fix_plan {
            obj["fix_plan"] = json!(plan);
        }
        if !self.related.is_empty() {
            obj["related"] = json!(
                self.related
                    .iter()
                    .map(|loc| {
                        json!({
                            "file": loc.file.display().to_string(),
                            "line": loc.position.map(|at| at.line),
                            "column": loc.position.map(|at| at.column),
                            "message": loc.message,
                        })
                    })
                    .collect::<Vec<_>>()
            );
        }
        obj
    }
}

/// Secondary diagnostic location serialized in structured check reports.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub(crate) struct RelatedDiagnosticJson {
    pub(crate) file: String,
    pub(crate) line: Option<usize>,
    pub(crate) column: Option<usize>,
    pub(crate) message: String,
}

/// One serialized lint finding emitted by MCP `check` and `fix` tools.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub(crate) struct IssueJson {
    pub(crate) package: String,
    pub(crate) rule: String,
    pub(crate) file: String,
    pub(crate) line: Option<usize>,
    pub(crate) column: Option<usize>,
    pub(crate) severity: String,
    pub(crate) message: String,
    pub(crate) fix: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) fix_plan: Option<crate::fix_spec::FixPlanKind>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) related: Vec<RelatedDiagnosticJson>,
}

/// Structured lint report returned by MCP `check` and `fix` tools.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub(crate) struct CheckReportJson {
    pub(crate) fixed: usize,
    pub(crate) fixable: usize,
    pub(crate) skipped: usize,
    pub(crate) issues: Vec<IssueJson>,
}

/// Everything one run found.
#[derive(Debug)]
pub(crate) struct Report {
    pub(crate) issues: Vec<Issue>,
    /// Number of fixes `--fix` wrote.
    pub(crate) fixed: usize,
    /// Number of files that could not be read, which the run named on stderr.
    pub(crate) skipped: usize,
}

impl Report {
    pub(crate) fn sarif(&self) -> Value {
        let ids: BTreeMap<_, _> = self
            .issues
            .iter()
            .map(|issue| (issue.id.to_string(), issue))
            .collect();
        let rules: Vec<_> = ids
            .iter()
            .map(|(id, issue)| {
                let mut rule = json!({
                    "id": id,
                    "shortDescription": {"text": issue.message},
                });
                if let Some(url) = &issue.help {
                    rule["helpUri"] = json!(url);
                }
                rule
            })
            .collect();
        let indexes: BTreeMap<_, _> = ids.keys().enumerate().map(|(n, id)| (id, n)).collect();
        let results: Vec<_> = self
            .issues
            .iter()
            .map(|issue| {
                let id = issue.id.to_string();
                let level = match issue.severity {
                    Severity::Error => "error",
                    Severity::Warning => "warning",
                    _ => "note",
                };
                let mut location = json!({
                    "artifactLocation": {"uri": artifact_uri(&issue.file)},
                });
                if let Some(position) = issue.position {
                    location["region"] = json!({
                        "startLine": position.line,
                        "startColumn": position.column,
                    });
                }
                let mut result = json!({
                    "ruleId": id,
                    "ruleIndex": indexes[&id],
                    "level": level,
                    "message": {"text": issue.message},
                    "locations": [{"physicalLocation": location}],
                });
                if !issue.related.is_empty() {
                    let related: Vec<Value> = issue
                        .related
                        .iter()
                        .enumerate()
                        .map(|(idx, loc)| {
                            let mut physical = json!({
                                "artifactLocation": {"uri": artifact_uri(&loc.file)},
                            });
                            if let Some(position) = loc.position {
                                physical["region"] = json!({
                                    "startLine": position.line,
                                    "startColumn": position.column,
                                });
                            }
                            json!({
                                "id": idx + 1,
                                "physicalLocation": physical,
                                "message": {"text": loc.message},
                            })
                        })
                        .collect();
                    result["relatedLocations"] = json!(related);
                }
                result
            })
            .collect();
        json!({
            "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
            "version": "2.1.0",
            "runs": [{
                "tool": {"driver": {
                    "name": "xpd",
                    "version": env!("CARGO_PKG_VERSION"),
                    "informationUri": env!("CARGO_PKG_HOMEPAGE"),
                    "rules": rules,
                }},
                "columnKind": "unicodeCodePoints",
                "results": results,
            }],
        })
    }

    pub(crate) fn github(&self) -> Vec<String> {
        self.issues
            .iter()
            .map(|issue| {
                let level = match issue.severity {
                    Severity::Error => "error",
                    Severity::Warning => "warning",
                    _ => "notice",
                };
                let file = annotation_property(&issue.file.to_string_lossy());
                let title = annotation_property(&issue.id.to_string());
                let position = issue.position.map_or_else(String::new, |position| {
                    format!(",line={},col={}", position.line, position.column)
                });
                let message = annotation_text(&issue.message);
                format!("::{level} file={file}{position},title={title}::{message}")
            })
            .collect()
    }

    /// Whether any issue has the severity `lowest` or a higher one, which makes `check` exit 1.
    pub(crate) fn has_issues_from(&self, lowest: Severity) -> bool {
        (self.issues.iter()).any(|i| i.severity >= lowest)
    }

    /// `fixable` counts the issues that `--fix` fixes at the `allowed` level.
    pub(crate) fn to_json(&self, allowed: Applicability) -> Value {
        let issues: Vec<Value> = self.issues.iter().map(Issue::to_json).collect();
        let fixable = self.issues.iter().filter(|i| i.fixable(allowed)).count();
        json!({"fixed": self.fixed, "fixable": fixable, "issues": issues})
    }

    /// Returns a typed JSON-schema-backed report for MCP `check` and `fix` tools, with every
    /// file shown relative to the project `root`, as the messages show it.
    pub(crate) fn to_structured(&self, allowed: Applicability, root: &Path) -> CheckReportJson {
        let shown = |file: &Path| {
            let relative = file.strip_prefix(root).unwrap_or(file);
            relative
                .strip_prefix(".")
                .unwrap_or(relative)
                .display()
                .to_string()
        };
        let issues = self
            .issues
            .iter()
            .map(|issue| IssueJson {
                package: issue.id.package().to_owned(),
                rule: issue.id.name().to_owned(),
                file: shown(&issue.file),
                line: issue.position.map(|at| at.line),
                column: issue.position.map(|at| at.column),
                severity: issue.severity.as_str().to_owned(),
                message: issue.message.clone(),
                fix: issue.fix.map(|f| f.as_str().to_owned()),
                fix_plan: issue.fix_plan,
                related: issue
                    .related
                    .iter()
                    .map(|loc| RelatedDiagnosticJson {
                        file: shown(&loc.file),
                        line: loc.position.map(|at| at.line),
                        column: loc.position.map(|at| at.column),
                        message: loc.message.clone(),
                    })
                    .collect(),
            })
            .collect();
        let fixable = self.issues.iter().filter(|i| i.fixable(allowed)).count();
        CheckReportJson {
            fixed: self.fixed,
            fixable,
            skipped: self.skipped,
            issues,
        }
    }

    /// Renders diagnostics as rustc-style annotated source snippets with ANSI styling.
    pub(crate) fn render_rich(&self, allowed: Applicability) -> String {
        use std::fmt::Write as _;

        let renderer = Renderer::styled().decor_style(DecorStyle::Unicode);
        let mut sources: HashMap<PathBuf, Option<String>> = HashMap::new();
        let mut out = String::new();

        for issue in &self.issues {
            let level = match issue.severity {
                Severity::Error => Level::ERROR,
                Severity::Warning => Level::WARNING,
                Severity::Info => Level::INFO,
                Severity::Hint | Severity::Off => Level::NOTE,
            };
            let fix_badge = issue.badge(allowed);
            let title = format!("{} [{}]{fix_badge}", issue.message, issue.id);
            let title_el = level.primary_title(title);

            let src_opt = sources
                .entry(issue.file.clone())
                .or_insert_with(|| fs::read_to_string(&issue.file).ok())
                .as_deref();

            let path_display = issue.file.display().to_string();
            let mut group = if let Some(src) = src_opt
                && let Some(span) = resolve_display_span(src, issue)
            {
                let snippet = Snippet::source(src)
                    .path(&path_display)
                    .annotation(AnnotationKind::Primary.span(span));
                title_el.element(snippet)
            } else {
                title_el.element(Level::NOTE.message(issue.line(allowed)))
            };

            for rel in &issue.related {
                let rel_place = match rel.position {
                    Some(Position { line, column }) => {
                        format!("{}:{line}:{column}", rel.file.display())
                    }
                    None => rel.file.display().to_string(),
                };
                group = group
                    .element(Level::NOTE.message(format!("related: {rel_place}: {}", rel.message)));
            }
            if let Some(help) = &issue.help {
                group = group.element(Level::HELP.message(format!("docs: {help}")));
            }

            let snippet_text = renderer.render(&[group]);
            let _ = writeln!(out, "{snippet_text}\n");
        }
        out
    }

    /// Formats the summary line with ANSI emphasis.
    pub(crate) fn styled_summary(&self, allowed: Applicability) -> String {
        let plain = self.summary(allowed);
        let accent = if self.issues.is_empty() {
            Style::new().bold().fg_color(Some(AnsiColor::Green.into()))
        } else {
            Style::new().bold().fg_color(Some(AnsiColor::Yellow.into()))
        };
        format!("{accent}xpd:{accent:#} {plain}")
    }

    /// For example `fixed 2, 3 issues, 1 fixable with --fix, 1 more with --fix --unsafe-fixes,
    /// 1 with a fix plan from --plan`.
    pub(crate) fn summary(&self, allowed: Applicability) -> String {
        let mut parts = Vec::new();
        if self.fixed > 0 {
            parts.push(format!("fixed {}", self.fixed));
        }
        parts.push(match self.issues.len() {
            1 => "1 issue".to_owned(),
            n => format!("{n} issues"),
        });
        let fixable = self.issues.iter().filter(|i| i.fixable(allowed)).count();
        if fixable > 0 {
            let flags = match allowed {
                Applicability::Safe => "--fix",
                Applicability::Unsafe => "--fix --unsafe-fixes",
            };
            parts.push(format!("{fixable} fixable with {flags}"));
        }
        let hidden = self.issues.iter().filter(|i| i.fix > Some(allowed)).count();
        if hidden > 0 {
            parts.push(format!("{hidden} more with --fix --unsafe-fixes"));
        }
        let planned = self.issues.iter().filter(|i| i.planned()).count();
        if planned > 0 {
            parts.push(format!("{planned} with a fix plan from --plan"));
        }
        parts.join(", ")
    }
}

fn resolve_display_span(src: &str, issue: &Issue) -> Option<Range<usize>> {
    if let Some(span) = &issue.primary_span
        && span.start < span.end
        && span.end <= src.len()
        && src.is_char_boundary(span.start)
        && src.is_char_boundary(span.end)
    {
        return Some(span.clone());
    }
    let pos = issue.position?;
    let mut offset = 0usize;
    for (idx, line) in src.split_inclusive('\n').enumerate() {
        if idx + 1 == pos.line {
            let trimmed = line.trim_end_matches(['\r', '\n']);
            let col_byte = trimmed
                .char_indices()
                .nth(pos.column.saturating_sub(1))
                .map_or(0, |(b, _)| b);
            let start = offset + col_byte;
            let end = (offset + trimmed.len()).max(start + 1).min(src.len());
            if start < end && src.is_char_boundary(start) && src.is_char_boundary(end) {
                return Some(start..end);
            }
            return None;
        }
        offset += line.len();
    }
    None
}

fn annotation_text(value: &str) -> String {
    value
        .replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

fn annotation_property(value: &str) -> String {
    annotation_text(value)
        .replace(':', "%3A")
        .replace(',', "%2C")
}

fn artifact_uri(path: &std::path::Path) -> String {
    use std::fmt::Write as _;

    let path = path.to_string_lossy().replace('\\', "/");
    let mut uri = String::new();
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/:".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            write!(uri, "%{byte:02X}").expect("writing into a String cannot fail");
        }
    }
    uri
}

#[cfg(test)]
#[path = "../tests/unit/anstyle_reset.rs"]
mod anstyle_reset_tests;
