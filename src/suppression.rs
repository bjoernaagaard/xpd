//! Inline `ast-grep-ignore` suppression parsing and `xpd/unused-suppression` reconciliation for
//! Rust-backed single-file and workspace rules.

use std::collections::{HashMap, HashSet};

use ast_grep_language::SupportLang;

use crate::report::Issue;
use crate::rule_id::RuleId;
use crate::syntax::{Root, parse_as};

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
        if language == SupportLang::Python {
            return Self::from_python(xpd_python::SyntaxView::parse(source).root(source));
        }
        Self::from_root(&parse_as(source, language))
    }

    pub(crate) fn from_python(root: xpd_python::PyNode<'_>) -> Self {
        let mut found = Self::default();
        for node in root
            .dfs()
            .filter(|node| node.kind() == xpd_python::SynKind::Comment)
        {
            if let Some(rules) = node.text().strip_prefix('#').and_then(parse_directive) {
                let line = node.line();
                found
                    .by_line
                    .entry(line)
                    .or_default()
                    .push(Directive { line, rules });
            }
        }
        found
    }

    pub(crate) fn from_root(root: &Root) -> Self {
        let mut by_line: HashMap<usize, Vec<Directive>> = HashMap::new();
        for node in root.root().dfs() {
            if !matches!(node.kind().as_ref(), "comment" | "line_comment") {
                continue;
            }
            let text = node.text();
            let Some(comment) = text.strip_prefix("//") else {
                continue;
            };
            let Some(rules) = parse_directive(comment) else {
                continue;
            };
            let line = node.start_pos().line() + 1;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_directive_inside_python_triple_quoted_string() {
        let src = concat!(
            "def f():\n",
            "    call(\n",
            "        \"\"\"\n",
            "# ast-grep-ignore\n",
            "\"\"\", flag=True,\n",
            "    )\n",
        );
        let sup = FileSuppressions::parse(src, SupportLang::Python);
        let rule = RuleId::qualified("untangle", "default-argument");
        assert_eq!(sup.matching_directive_line(4, &rule), None);
        assert_eq!(sup.matching_directive_line(5, &rule), None);
    }

    #[test]
    fn honors_real_python_preceding_and_inline_directives() {
        let src = concat!(
            "# ast-grep-ignore: untangle/default-argument\n",
            "call(flag=True)\n",
            "x = \"# ast-grep-ignore\"  # ast-grep-ignore: default-argument\n",
        );
        let sup = FileSuppressions::parse(src, SupportLang::Python);
        let rule = RuleId::qualified("untangle", "default-argument");
        let other = RuleId::qualified("untangle", "other-rule");
        assert_eq!(sup.matching_directive_line(2, &rule), Some(1));
        assert_eq!(sup.matching_directive_line(2, &other), None);
        assert_eq!(sup.matching_directive_line(3, &rule), Some(3));
    }

    #[test]
    fn ignores_directive_inside_multiline_template_and_raw_strings() {
        let js_src = "const s = `\n// ast-grep-ignore\n`;\ncall();\n";
        let js_sup = FileSuppressions::parse(js_src, SupportLang::JavaScript);
        let rule = RuleId::qualified("optimize", "repeated-call");
        assert_eq!(js_sup.matching_directive_line(3, &rule), None);

        let rs_src = "fn f<'a>(_x: &str) { // ast-grep-ignore: repeated-call\n    let s = r#\"\n// ast-grep-ignore\n\"#;\n    let _ = s;\n}\n";
        let rs_sup = FileSuppressions::parse(rs_src, SupportLang::Rust);
        assert_eq!(rs_sup.matching_directive_line(1, &rule), Some(1));
        assert_eq!(rs_sup.matching_directive_line(4, &rule), None);
    }
}
