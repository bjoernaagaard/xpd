//! Inline `ast-grep-ignore` suppression parsing and `xpd/unused-suppression` reconciliation for
//! Rust-backed single-file and workspace rules.

use std::collections::{HashMap, HashSet};

use ast_grep_language::SupportLang;

use crate::report::Issue;
use crate::rule_id::RuleId;

const DIRECTIVE: &str = "ast-grep-ignore";

/// One parsed `ast-grep-ignore` comment on a 1-based line.
#[derive(Debug, Clone)]
struct Directive {
    line: usize,
    rules: Vec<String>,
}

impl Directive {
    fn matches(&self, rule_id: &RuleId) -> bool {
        if self.rules.is_empty() {
            return true;
        }
        let qualified = rule_id.to_string();
        let bare = rule_id.name();
        self.rules
            .iter()
            .any(|selector| selector == &qualified || selector == bare)
    }
}

/// All `ast-grep-ignore` directives parsed from one source file.
#[derive(Debug, Default, Clone)]
pub(crate) struct FileSuppressions {
    by_line: HashMap<usize, Vec<Directive>>,
}

impl FileSuppressions {
    /// Parses `# ast-grep-ignore` (Python) or `// ast-grep-ignore` (JS/TS/Go/Rust) directives.
    pub(crate) fn parse(source: &str, language: SupportLang) -> Self {
        if !source.contains(DIRECTIVE) {
            return Self::default();
        }
        let marker = match language {
            SupportLang::Python => "#",
            _ => "//",
        };
        let mut by_line: HashMap<usize, Vec<Directive>> = HashMap::new();
        for (index, raw_line) in source.lines().enumerate() {
            let Some(comment) = comment_tail(raw_line, marker) else {
                continue;
            };
            let Some(rules) = parse_directive(comment) else {
                continue;
            };
            let line = index + 1;
            by_line
                .entry(line)
                .or_default()
                .push(Directive { line, rules });
        }
        Self { by_line }
    }

    /// Whether `rule_id` at 1-based `line` is suppressed by an inline or preceding-line directive,
    /// returning the 1-based line number of the matching directive when suppressed.
    pub(crate) fn matching_directive_line(&self, line: usize, rule_id: &RuleId) -> Option<usize> {
        let candidate_lines = [Some(line), line.checked_sub(1).filter(|prev| *prev >= 1)];
        for candidate in candidate_lines.into_iter().flatten() {
            if let Some(directives) = self.by_line.get(&candidate)
                && directives.iter().any(|dir| dir.matches(rule_id))
            {
                return Some(candidate);
            }
        }
        None
    }

    /// Whether a file-level diagnostic (no specific line) is suppressed by a directive on line 1.
    pub(crate) fn matching_file_directive_line(&self, rule_id: &RuleId) -> Option<usize> {
        self.by_line.get(&1).and_then(|directives| {
            directives
                .iter()
                .find(|dir| dir.matches(rule_id))
                .map(|dir| dir.line)
        })
    }

    /// 1-based lines of directives that explicitly name a cross-file `untangle` rule (which is
    /// not evaluated during single-file scans and must not trigger `xpd/unused-suppression`).
    pub(crate) fn cross_file_untangle_lines(&self, active_untangle: &[&str]) -> Vec<usize> {
        let mut lines = Vec::new();
        for (&line, directives) in &self.by_line {
            let names_cross_file = directives.iter().any(|dir| {
                !dir.rules.is_empty()
                    && dir.rules.iter().any(|selector| {
                        let bare = selector.strip_prefix("untangle/").unwrap_or(selector);
                        bare != "default-argument"
                            && active_untangle.contains(&bare)
                            && (selector.starts_with("untangle/") || selector == bare)
                    })
            });
            if names_cross_file {
                lines.push(line);
            }
        }
        lines
    }
}

/// Drops `xpd/unused-suppression` issues on lines consumed by Rust-backed or workspace rules.
pub(crate) fn drop_consumed_unused(
    issues: &mut Vec<Issue>,
    consumed: &HashMap<std::path::PathBuf, HashSet<usize>>,
) {
    if consumed.is_empty() {
        return;
    }
    issues.retain(|issue| {
        if !(issue.id.package() == "xpd" && issue.id.name() == "unused-suppression") {
            return true;
        }
        let Some(pos) = issue.position else {
            return true;
        };
        !consumed
            .get(&issue.file)
            .is_some_and(|lines| lines.contains(&pos.line))
    });
}

fn comment_tail<'a>(line: &'a str, marker: &str) -> Option<&'a str> {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let bytes = line.as_bytes();
    let marker_bytes = marker.as_bytes();
    let mut idx = 0;
    while idx < bytes.len() {
        let ch = bytes[idx];
        if escaped {
            escaped = false;
            idx += 1;
            continue;
        }
        if (in_single || in_double) && ch == b'\\' {
            escaped = true;
            idx += 1;
            continue;
        }
        if !in_double && ch == b'\'' {
            in_single = !in_single;
            idx += 1;
            continue;
        }
        if !in_single && ch == b'"' {
            in_double = !in_double;
            idx += 1;
            continue;
        }
        if !in_single
            && !in_double
            && idx + marker_bytes.len() <= bytes.len()
            && &bytes[idx..idx + marker_bytes.len()] == marker_bytes
        {
            return Some(&line[idx + marker_bytes.len()..]);
        }
        idx += 1;
    }
    None
}

fn parse_directive(comment: &str) -> Option<Vec<String>> {
    let trimmed = comment.trim_start();
    let rest = trimmed.strip_prefix(DIRECTIVE)?;
    if rest.is_empty() {
        return Some(Vec::new());
    }
    if let Some(after_colon) = rest.strip_prefix(':') {
        let rules = after_colon
            .split(',')
            .map(str::trim)
            .filter_map(|part| part.split_whitespace().next())
            .filter(|part| !part.is_empty())
            .map(str::to_owned)
            .collect();
        return Some(rules);
    }
    rest.starts_with(char::is_whitespace).then(Vec::new)
}
