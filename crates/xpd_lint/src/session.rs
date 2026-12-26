//! Single documents on single nodes of one file.

use regex_automata::meta::Regex;
use ruff_diagnostics::Edit;
use xpd_fix::template::{Captured, FixTemplate, Nodes, Side, Tests};
use xpd_python::SyntaxView;
use xpd_rule_ir::{DocumentId, Expansion, OpId, RegexId};

use crate::env::Value;
use crate::eval::Eval;
use crate::scan::{Linter, Match, Scratch};

/// A linter on one file.
pub struct Session<'a> {
    linter: &'a Linter,
    view: &'a SyntaxView,
    source: &'a str,
    scratch: Scratch,
}

impl Linter {
    /// Starts to work on one file. `view` must come from `source`.
    pub fn session<'a>(&'a self, view: &'a SyntaxView, source: &'a str) -> Session<'a> {
        let mut scratch = Scratch::default();
        self.prepare(view, source, &mut scratch);
        Session {
            linter: self,
            view,
            source,
            scratch,
        }
    }
}

impl Session<'_> {
    /// The match of `document` on `node`.
    pub fn find(&mut self, document: DocumentId, node: u32) -> Option<Match> {
        self.eval().document(document, node)
    }

    /// The edit that the `fix` of the document makes for `found`. `None` when it has no `fix`.
    pub fn fix(&mut self, found: &Match) -> Option<Edit> {
        let template = FixTemplate::of(self.linter.program().document(found.document))?;
        Some(template.apply(self, found.node, &found.captures))
    }

    fn eval(&mut self) -> Eval<'_> {
        Eval {
            linter: self.linter,
            program: self.linter.program(),
            view: self.view,
            source: self.source,
            scratch: &mut self.scratch,
        }
    }

    /// An empty scope that already holds `outer`.
    fn eval_with(&mut self, outer: &[Captured]) -> Eval<'_> {
        self.scratch.env.reset();
        for captured in outer {
            let value = match captured.nodes {
                Nodes::One(node) => Value::One(node),
                Nodes::Many { first, count } => Value::Many { first, count },
            };
            self.scratch.env.bind(captured.capture, value);
        }
        self.eval()
    }
}

impl<'a> Tests<'a> for Session<'a> {
    fn view(&self) -> &'a SyntaxView {
        self.view
    }

    fn source(&self) -> &'a str {
        self.source
    }

    fn regex(&self, id: RegexId) -> &'a Regex {
        self.linter.regex(id)
    }

    fn captures(&mut self, test: OpId, node: u32, outer: &[Captured]) -> Option<Vec<Captured>> {
        let mut eval = self.eval_with(outer);
        eval.passes(test, node).then(|| eval.captures())
    }

    fn sibling(
        &mut self,
        expansion: Expansion,
        side: Side,
        node: u32,
        outer: &[Captured],
    ) -> Option<u32> {
        let Expansion { then, stop } = expansion;
        self.eval_with(outer).sibling(then, stop, side, node)
    }
}
