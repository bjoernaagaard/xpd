//! Turns the matches of the compiled rules into the matches that ast-grep would report.
//!
//! The metadata checks, messages and fixes of a rule still read the tree of ast-grep. So each hit
//! leads to the node with the same kind and range, and the matcher of ast-grep runs on that one
//! node to bind the metavariables.

use std::collections::HashMap;

use ast_grep_config::CombinedScan;
use ast_grep_core::NodeMatch;
use ast_grep_core::matcher::MatcherExt;
use xpd_lint::Suppressions;
use xpd_python::SyntaxView;

use super::{AstGrepScanner, PackRule, Parsed, RawMatch, ScanPlan};
use crate::detection::{Detected, Hit, hits_of, local_hits};
use crate::rule::Rule;
use crate::syntax::{Node, Root};

/// The nodes of `root` with this kind and range, outermost first.
fn nodes<'r>(root: &'r Root, start: u32, end: u32, kind: &str) -> Vec<Node<'r>> {
    let range = start as usize..end as usize;
    let top = root.root();
    let inner = top
        .get_inner_node()
        .descendant_for_byte_range(range.start, range.end);
    let inner = inner.map(|node| root.adopt(node));
    let mut found: Vec<Node<'r>> = std::iter::successors(inner, Node::parent)
        .take_while(|node| node.range() == range)
        .filter(|node| node.kind() == kind)
        .collect();
    found.reverse();
    if found.is_empty() {
        found.extend(
            top.dfs()
                .find(|node| node.range() == range && node.kind() == kind),
        );
    }
    found
}

fn bridge<'r>(root: &'r Root, rule: &Rule, hit: Hit) -> Option<RawMatch<'r>> {
    nodes(root, hit.start, hit.end, hit.kind.name())
        .into_iter()
        .find_map(|node| rule.config.matcher.match_node(node))
}

impl<'c> ScanPlan<'c> {
    /// The matches of each selected rule when ast-grep runs all of them, in the order of
    /// `selected`, and then the unused suppression comments.
    pub(super) fn ast_grep_matches<'r>(
        &self,
        parsed: &Parsed<'r>,
    ) -> Vec<(PackRule<'c>, Vec<RawMatch<'r>>)> {
        if !self.suppressions {
            let scanner = self
                .all
                .get_or_init(|| AstGrepScanner::new(self.selected.clone(), self.language));
            let found = scanner.scan(parsed);
            return self.selected.iter().copied().zip(found).collect();
        }
        let combined = self.combined.get_or_init(|| {
            let rules = self.selected.iter().chain(&self.inactive);
            let mut combined = CombinedScan::new(rules.map(|(_, rule)| &rule.config).collect());
            if let Some((_, rule)) = self.unused {
                combined.set_unused_suppression_rule(&rule.config);
            }
            combined
        });
        let mut found: HashMap<_, _> = combined
            .scan(parsed.root, false)
            .matches
            .into_iter()
            .map(|(config, matches)| (std::ptr::from_ref(config), matches))
            .collect();
        let rules = self.selected.iter().copied().chain(self.unused);
        rules
            .filter_map(|rule| Some((rule, found.remove(&std::ptr::from_ref(&rule.1.config))?)))
            .collect()
    }

    /// The same as [`ScanPlan::ast_grep_matches`], with the hits of the compiled rules. ast-grep
    /// only runs the rules of a project that do not compile.
    pub(super) fn compiled_matches<'r>(
        &self,
        parsed: &Parsed<'r>,
        detected: &Detected,
    ) -> Vec<(PackRule<'c>, Vec<RawMatch<'r>>)> {
        let (root, src) = (parsed.root, parsed.src);
        let rules = || self.selected.iter().chain(&self.inactive).copied();
        let local = || rules().filter(|(pack, _)| pack.is_local());
        let linter = local().find_map(|(pack, _)| pack.linter.as_deref());
        let view = (self.suppressions || linter.is_some()).then(|| SyntaxView::parse(src));
        let project = linter.zip(view.as_ref()).map_or_default(|(linter, view)| {
            let modules: Vec<&str> = local().map(|(pack, _)| pack.module.as_str()).collect();
            local_hits(linter, view, src, &modules)
        });
        let mut suppressions = view
            .as_ref()
            .filter(|_| self.suppressions)
            .map_or_default(|view| Suppressions::of(view, src));
        let line = |offset: u32| view.as_ref().map_or(0, |view| view.line_of(offset));

        let interpreted = self.interpreted.get_or_init(|| {
            let interpreted = rules().filter(|(_, rule)| rule.compiled.is_none());
            AstGrepScanner::new(interpreted.collect(), self.language)
        });
        let mut interpreted = interpreted.scan(parsed).into_iter();
        let mut found = Vec::new();
        for (index, (pack, rule)) in rules().enumerate() {
            let mut kept = |start: u32| {
                suppressions.is_empty() || !suppressions.suppress(&rule.config.id, line(start))
            };
            let raw: Vec<RawMatch<'r>> = if let Some(document) = rule.compiled {
                let hits = if pack.is_local() {
                    &project
                } else {
                    &detected.bundled
                };
                let mut hits: Vec<Hit> = hits_of(hits, document).to_vec();
                hits.retain(|hit| kept(hit.start));
                if index >= self.selected.len() {
                    continue;
                }
                hits.iter()
                    .filter_map(|hit| bridge(root, rule, *hit))
                    .collect()
            } else {
                let mut raw = interpreted.next().unwrap_or_default();
                raw.retain(|found| u32::try_from(found.range().start).is_ok_and(&mut kept));
                raw
            };
            if index < self.selected.len() && !raw.is_empty() {
                found.push(((pack, rule), raw));
            }
        }
        if let Some(unused) = self.unused {
            let comments = suppressions.unused().into_iter().filter_map(|comment| {
                let comments = nodes(root, comment.start, comment.end, "comment");
                comments.into_iter().next().map(NodeMatch::from)
            });
            found.push((unused, comments.collect()));
        }
        found
    }
}
