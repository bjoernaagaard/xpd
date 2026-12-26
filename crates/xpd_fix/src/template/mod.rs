//! The `fix` of a rule file, applied to a match.
//!
//! A template is code with metavariables, and copies what they hold byte for byte. Only the indent
//! of code with several lines changes, so that it fits its new place.

mod case;
mod indent;

use std::borrow::Cow;
use std::ops::Range;

use regex_automata::meta::Regex;
use regex_automata::util::captures::Captures;
use ruff_diagnostics::Edit;
use rustc_hash::FxHashMap;
use xpd_python::SyntaxView;
use xpd_rule_ir::{
    CaptureId, Expansion, OpId, RegexId, Rewriter, RuleDocument, Template, TemplateFix, TextChange,
    Transform, Variable, last_indent,
};

use crate::edit::{range_of, replace, splice, text_of};

/// What a metavariable held when its document matched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Captured {
    pub capture: CaptureId,
    pub nodes: Nodes,
    /// The bytes from the first to the last node. `None` when `$$$NAME` holds no node.
    pub range: Option<Range<u32>>,
}

/// The nodes of a metavariable, by their index in the [`SyntaxView`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nodes {
    /// The node of `$NAME`.
    One(u32),
    /// `$$$NAME`: `count` siblings from `first` on.
    Many { first: u32, count: u32 },
}

impl Nodes {
    fn is_multiple(self) -> bool {
        matches!(self, Self::Many { .. })
    }
}

impl Captured {
    /// Whether the metavariable is written `$$$NAME`.
    pub fn is_multiple(&self) -> bool {
        self.nodes.is_multiple()
    }
}

/// The direction in which to look for a sibling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Before,
    After,
}

/// Runs the tests of a compiled program on one file. The linter implements this, so that a
/// template can match nodes without a dependency on it.
pub trait Tests<'a> {
    fn view(&self) -> &'a SyntaxView;

    fn source(&self) -> &'a str;

    fn regex(&self, id: RegexId) -> &'a Regex;

    /// What the metavariables hold after `node` passed `test`, starting with those in `outer`.
    fn captures(&mut self, test: OpId, node: u32, outer: &[Captured]) -> Option<Vec<Captured>>;

    /// The nearest sibling of `node` on `side` that passes the test of `expansion`.
    fn sibling(
        &mut self,
        expansion: Expansion,
        side: Side,
        node: u32,
        outer: &[Captured],
    ) -> Option<u32>;
}

/// The compiled `fix` of a rule document.
#[derive(Debug, Clone, Copy)]
pub struct FixTemplate<'p> {
    fix: &'p TemplateFix,
    rewriters: &'p [Rewriter],
}

impl<'p> FixTemplate<'p> {
    /// `None` when `document` has no `fix`.
    pub fn of(document: &'p RuleDocument) -> Option<Self> {
        Some(Self {
            fix: document.fix.as_ref()?,
            rewriters: &document.rewriters,
        })
    }

    /// The edit for a match on `node`, where the metavariables hold `captures`.
    pub fn apply<'a>(&self, tests: &mut impl Tests<'a>, node: u32, captures: &[Captured]) -> Edit {
        self.edit(tests, self.fix, node, captures, captures)
    }

    /// The edit of `fix`, which is the one of the document or of a rewriter. A rewriter inside
    /// starts with `outer`, the metavariables of the document.
    fn edit<'a>(
        &self,
        tests: &mut impl Tests<'a>,
        fix: &TemplateFix,
        node: u32,
        captures: &[Captured],
        outer: &[Captured],
    ) -> Edit {
        let mut values = Values {
            source: tests.source(),
            captures,
            made: FxHashMap::default(),
        };
        for transform in &fix.transforms {
            let text = self.transformed(tests, transform, &values, outer);
            let text = match values.range(transform.source) {
                Some(range) => {
                    indent::shift(&text, last_indent(&values.source[..range.start]), 0).into_owned()
                }
                None => text,
            };
            values.made.insert(transform.name, text);
        }
        let mut range = bytes(tests.view(), node);
        let text = values.fill(&fix.template);
        let text = indent::shift(&text, 0, last_indent(&values.source[..range.start])).into_owned();
        let mut end = |expansion: Option<Expansion>, side| {
            let sibling = tests.sibling(expansion?, side, node, captures)?;
            Some(bytes(tests.view(), sibling))
        };
        if let Some(sibling) = end(fix.expand_start, Side::Before) {
            range.start = sibling.start;
        }
        if let Some(sibling) = end(fix.expand_end, Side::After) {
            range.end = sibling.end;
        }
        replace(range, text)
    }

    /// The text of `transform`, which is empty when its source holds nothing.
    fn transformed<'a>(
        &self,
        tests: &mut impl Tests<'a>,
        transform: &Transform,
        values: &Values<'_>,
        outer: &[Captured],
    ) -> String {
        let Some(text) = values.text(transform.source) else {
            return String::new();
        };
        match &transform.change {
            TextChange::Replace { pattern, by } => replace_all(tests.regex(*pattern), text, by),
            TextChange::Substring { start, end } => substring(text, *start, *end),
            TextChange::Convert { case, separators } => {
                case::convert(text, *case, separators.as_deref())
            }
            TextChange::Rewrite { rewriters, join } => {
                let edits = self.rewrites(tests, rewriters, values.nodes(transform.source), outer);
                let Some(range) = values.range(transform.source) else {
                    return String::new();
                };
                let edits = edits.into_iter().map(|edit| {
                    let at = range_of(&edit);
                    let at =
                        at.start.saturating_sub(range.start)..at.end.saturating_sub(range.start);
                    replace(at, text_of(&edit))
                });
                let edits: Vec<Edit> = edits.collect();
                match join {
                    Some(join) => joined(&edits, join),
                    None => splice(text, &edits),
                }
            }
        }
    }

    /// The edits of the first of `rewriters` that matches on each node in `nodes`.
    fn rewrites<'a>(
        &self,
        tests: &mut impl Tests<'a>,
        rewriters: &[u32],
        nodes: Option<Nodes>,
        outer: &[Captured],
    ) -> Vec<Edit> {
        let view = tests.view();
        let nodes = match nodes {
            Some(Nodes::One(node)) => node..view.node(node).after,
            Some(Nodes::Many { first, count }) => {
                first..(0..count).fold(first, |node, _| view.node(node).after)
            }
            None => return Vec::new(),
        };
        let mut edits = Vec::new();
        for node in nodes {
            for rewriter in rewriters {
                let rewriter = &self.rewriters[*rewriter as usize];
                if let Some(captures) = tests.captures(rewriter.matcher, node, outer) {
                    edits.push(self.edit(tests, &rewriter.fix, node, &captures, outer));
                    break;
                }
            }
        }
        edits
    }
}

fn bytes(view: &SyntaxView, node: u32) -> Range<usize> {
    let node = view.node(node);
    node.start as usize..node.end as usize
}

/// What the metavariables of a template stand for.
struct Values<'v> {
    source: &'v str,
    captures: &'v [Captured],
    made: FxHashMap<CaptureId, String>,
}

impl Values<'_> {
    fn captured(&self, variable: Variable) -> Option<&Captured> {
        self.captures.iter().find(|captured| match variable {
            Variable::One(name) => captured.capture == name && !captured.is_multiple(),
            Variable::Many(name) => captured.capture == name && captured.is_multiple(),
            Variable::Made(_) => false,
        })
    }

    fn nodes(&self, variable: Variable) -> Option<Nodes> {
        Some(self.captured(variable)?.nodes)
    }

    fn range(&self, variable: Variable) -> Option<Range<usize>> {
        let range = self.captured(variable)?.range.as_ref()?;
        Some(range.start as usize..range.end as usize)
    }

    /// The text that a transform reads. A name that no node has can belong to another transform.
    fn text(&self, variable: Variable) -> Option<&str> {
        match (self.range(variable), variable) {
            (Some(range), _) => Some(&self.source[range]),
            (None, Variable::One(name) | Variable::Made(name)) => {
                self.made.get(&name).map(String::as_str)
            }
            (None, Variable::Many(_)) => None,
        }
    }

    /// What the template writes for `variable` where its line is indented by `indent`.
    fn written(&self, variable: Variable, indent: u32) -> Cow<'_, str> {
        let text = match variable {
            Variable::Made(name) => {
                let made = self.made.get(&name);
                made.map(|text| indent::shift(text, 0, indent))
            }
            _ => self
                .range(variable)
                .map(|range| indent::copy(self.source, range, indent)),
        };
        text.unwrap_or_default()
    }

    fn fill(&self, template: &Template) -> String {
        let mut text = template.head.clone();
        for part in &template.parts {
            text.push_str(&self.written(part.variable, part.indent));
            text.push_str(&part.tail);
        }
        text
    }
}

/// `text` with `by` over every match of `pattern`. `$1` and `${name}` in `by` are groups.
fn replace_all(pattern: &Regex, text: &str, by: &str) -> String {
    let group = |captures: &Captures, index: usize, out: &mut String| {
        out.push_str(captures.get_group(index).map_or("", |span| &text[span]));
    };
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for captures in pattern.captures_iter(text) {
        let Some(found) = captures.get_match() else {
            continue;
        };
        out.push_str(&text[copied..found.start()]);
        regex_automata::util::interpolate::string(
            by,
            |index, out| group(&captures, index, out),
            |name| captures.group_info().to_index(captures.pattern()?, name),
            &mut out,
        );
        copied = found.end();
    }
    out.push_str(&text[copied..]);
    out
}

/// The characters of `text` from `start` to `end`. A negative number counts from the end.
fn substring(text: &str, start: Option<i32>, end: Option<i32>) -> String {
    let length = text.chars().count();
    let position = |at: i32| {
        let distance = at.unsigned_abs() as usize;
        if at < 0 {
            length.saturating_sub(distance)
        } else {
            distance.min(length)
        }
    };
    let (start, end) = (start.map_or(0, position), end.map_or(length, position));
    let kept = end.saturating_sub(start);
    text.chars().skip(start).take(kept).collect()
}

/// The texts of `edits` with `between` between them. An edit that starts inside the one before it
/// is left out.
fn joined(edits: &[Edit], between: &str) -> String {
    let mut texts = Vec::with_capacity(edits.len());
    let mut end = 0;
    for edit in edits {
        let range = range_of(edit);
        if texts.is_empty() || range.start >= end {
            texts.push(text_of(edit));
            end = range.end;
        }
    }
    texts.join(between)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_replacement_can_name_groups() {
        let pattern = Regex::new(r"(?P<key>\w+)=(\d)").expect("a valid expression");
        let text = replace_all(&pattern, "f(a=1, b=2)", "$key: ${2}$$");
        assert_eq!(text, "f(a: 1$, b: 2$)");
        assert_eq!(replace_all(&pattern, "f()", "x"), "f()");
        let empty = Regex::new("x*").expect("a valid expression");
        assert_eq!(replace_all(&empty, "äb", "-"), "-ä-b-");
    }

    #[test]
    fn a_substring_can_count_from_the_end() {
        assert_eq!(substring("'äbc'", Some(1), Some(-1)), "äbc");
        assert_eq!(substring("abc", None, Some(9)), "abc");
        assert_eq!(substring("abc", Some(-9), Some(1)), "a");
        assert_eq!(substring("abc", Some(2), Some(1)), "");
    }

    #[test]
    fn joined_edits_do_not_overlap() {
        let edits = [replace(0..4, "a"), replace(2..3, "b"), replace(4..6, "c")];
        assert_eq!(joined(&edits, ", "), "a, c");
        assert_eq!(joined(&[], ", "), "");
    }
}
