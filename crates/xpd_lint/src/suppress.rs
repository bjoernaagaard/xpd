//! `ast-grep-ignore` comments.

use std::collections::BTreeMap;

use rustc_hash::FxHashMap;
use xpd_python::{SynKind, SyntaxView};

const DIRECTIVE: &str = "ast-grep-ignore";

/// A comment that starts with `ast-grep-ignore`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suppression {
    /// The comment.
    pub node: u32,
    pub start: u32,
    pub end: u32,
    /// The rules that the comment names after a colon. Without a colon it covers every rule.
    rules: Option<Vec<String>>,
    used: bool,
}

impl Suppression {
    fn covers(&self, rule: &str) -> bool {
        let rules = self.rules.as_ref();
        rules.is_none_or(|rules| rules.iter().any(|name| name == rule))
    }
}

/// The `ast-grep-ignore` comments of a file, read as ast-grep reads them.
///
/// After code, a comment covers the first line of the statement or expression that it follows. On
/// a line of its own, it covers the next line. On the first line of a file with a gap after it,
/// it covers the whole file.
#[derive(Debug, Clone, Default)]
pub struct Suppressions {
    all: Vec<Suppression>,
    /// The position in `all` of the comment that covers the file.
    file: Option<usize>,
    lines: FxHashMap<usize, usize>,
}

fn is_directive(comment: &str) -> bool {
    comment
        .trim_start_matches(|character: char| !character.is_alphabetic())
        .starts_with(DIRECTIVE)
}

fn named_rules(comment: &str) -> Option<Vec<String>> {
    let (_, after) = comment.split_once(DIRECTIVE)?;
    let (_, rules) = after.split_once(':')?;
    let names = rules
        .split(',')
        .filter_map(|name| name.trim_start().split(' ').next());
    Some(names.map(|name| name.trim_end().to_owned()).collect())
}

impl Suppressions {
    pub fn of(view: &SyntaxView, source: &str) -> Self {
        let mut found = Self::default();
        if !source.contains(DIRECTIVE) {
            return found;
        }
        for (index, node) in (0..).zip(view.nodes()) {
            if node.kind != SynKind::Comment {
                continue;
            }
            let comment = view.text(index, source);
            if !is_directive(comment) {
                continue;
            }
            let rules = named_rules(comment);
            let covers_all = rules.is_none();
            found.all.push(Suppression {
                node: index,
                start: node.start,
                end: node.end,
                rules,
                used: false,
            });
            let position = found.all.len() - 1;
            let line = view.line_of(node.start);
            let code = node.previous_sibling().map(|before| view.node(before));
            let code = code.filter(|code| view.line_of(code.end) == line);
            let after = view.next_sibling(index).map(|next| view.node(next));
            let gap = after.is_none_or(|after| view.line_of(after.start) >= 2);
            if line == 0 && code.is_none() && gap {
                found.file = Some(position);
                if covers_all {
                    break;
                }
            } else {
                let line = code.map_or(line + 1, |code| view.line_of(code.start));
                found.lines.insert(line, position);
            }
        }
        found
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    fn covering(&self, rule: &str, line: usize) -> Option<usize> {
        let places = [self.file, self.lines.get(&line).copied()];
        places
            .into_iter()
            .flatten()
            .find(|position| self.all[*position].covers(rule))
    }

    /// Whether a comment covers a match of `rule` that starts on `line`. The comment then counts
    /// as used.
    pub fn suppress(&mut self, rule: &str, line: usize) -> bool {
        let covering = self.covering(rule, line);
        if let Some(position) = covering {
            self.all[position].used = true;
        }
        covering.is_some()
    }

    /// The comments that covered no match, in the order of the file. A file that is suppressed as
    /// a whole has none.
    pub fn unused(&self) -> Vec<&Suppression> {
        if self.file.is_some_and(|file| self.all[file].rules.is_none()) {
            return Vec::new();
        }
        let unused: BTreeMap<u32, &Suppression> = self
            .all
            .iter()
            .filter(|suppression| !suppression.used)
            .map(|suppression| (suppression.start, suppression))
            .collect();
        unused.into_values().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn covered(source: &str, rule: &str) -> (Vec<usize>, usize) {
        let mut found = Suppressions::of(&SyntaxView::parse(source), source);
        let lines = (0..source.lines().count())
            .filter(|line| found.suppress(rule, *line))
            .collect();
        (lines, found.unused().len())
    }

    #[test]
    fn a_comment_covers_the_line_that_it_belongs_to() {
        for (source, lines, unused) in [
            ("x = 1\n# ast-grep-ignore\ny = 2\n", vec![2], 0),
            ("x = 1  # ast-grep-ignore: a/b\ny = 2\n", vec![0], 0),
            (
                "x = f(\n    1,\n)  # ast-grep-ignore: a/b, c/d\n",
                vec![0],
                0,
            ),
            ("x = 1  # ast-grep-ignore: c/d\n", vec![], 1),
            ("x = 1  # see ast-grep-ignore\n", vec![], 0),
            (
                "# ast-grep-ignore: a/b\n\nx = 1\ny = 2\n",
                vec![0, 1, 2, 3],
                0,
            ),
            (
                "# ast-grep-ignore\n\nx = 1  # ast-grep-ignore: c/d\n",
                vec![0, 1, 2],
                0,
            ),
            ("# ast-grep-ignore: a/b\nx = 1\ny = 2\n", vec![1], 0),
        ] {
            assert_eq!(covered(source, "a/b"), (lines, unused), "{source}");
        }
    }
}
