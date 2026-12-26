//! Runs one operation on one node.

use xpd_fix::template::Side;
use xpd_python::{SynKind, SyntaxView};
use xpd_rule_ir::{
    AtomId, CaptureId, FieldId, KindId, MatcherOp, OpId, PatternNode, RuleProgram, Stop, TextSet,
};

use crate::env::{Env, Value};
use crate::scan::{Linter, Scratch, kind_of};

/// One file while a linter runs over it.
pub(crate) struct Eval<'a> {
    pub(crate) linter: &'a Linter,
    pub(crate) program: &'a RuleProgram,
    pub(crate) view: &'a SyntaxView,
    pub(crate) source: &'a str,
    pub(crate) scratch: &'a mut Scratch,
}

/// How a node compares with a node of a pattern.
enum Fit {
    Yes,
    /// The pattern can go on with the next node.
    Skip,
    No,
}

impl Eval<'_> {
    pub(crate) fn atom(&self, node: u32) -> AtomId {
        self.scratch.atoms[node as usize]
    }

    fn kind(&self, node: u32) -> KindId {
        kind_of(self.view.node(node).kind)
    }

    fn text(&self, node: u32) -> &str {
        self.view.text(node, self.source)
    }

    /// Whether `node` passes `op`. The result of an operation that depends on nothing but the node
    /// is kept.
    pub(crate) fn passes(&mut self, op: OpId, node: u32) -> bool {
        let info = self.program.infos[op.index()];
        if !self.program.kind_sets[info.kinds.index()].contains(self.kind(node)) {
            return false;
        }
        let Some(memo) = info.memo else {
            return self.run(op, node);
        };
        if let Some(known) = self.scratch.memo.get(memo, node) {
            return known;
        }
        let result = self.run(op, node);
        self.scratch.memo.set(memo, node, result);
        result
    }

    fn env(&mut self) -> &mut Env {
        &mut self.scratch.env
    }

    /// Whether `node` passes `op`, whatever the metavariables hold.
    fn passes_alone(&mut self, op: OpId, node: u32) -> bool {
        let entered = self.env().enter(false);
        let result = self.passes(op, node);
        self.env().undo(Env::mark_of(entered));
        self.env().leave(entered);
        result
    }

    /// Runs `test` and takes its bindings back when it fails.
    fn attempt(&mut self, test: impl FnOnce(&mut Self) -> bool) -> bool {
        let mark = self.env().mark();
        let result = test(self);
        if !result {
            self.env().undo(mark);
        }
        result
    }

    /// Runs `op` on a node of a kind that it accepts, so a test of the kind has passed already.
    fn run(&mut self, op: OpId, node: u32) -> bool {
        self.scratch.stats.evals += 1;
        let program = self.program;
        match program.ops[op.index()] {
            MatcherOp::Kind(_) | MatcherOp::KindIn(_) => true,
            MatcherOp::Pattern(pattern) => {
                let pattern = &program.patterns[pattern.index()].node;
                self.attempt(|eval| match pattern {
                    PatternNode::Capture { .. } | PatternNode::Any { .. } => {
                        eval.metavariable(pattern, node)
                    }
                    _ => matches!(eval.fit(pattern, node), Fit::Yes),
                })
            }
            MatcherOp::TextIn(set) => self.text_in(&program.text_sets[set.index()], node),
            MatcherOp::TailIn { names, dotted } => {
                self.tail_in(&program.text_sets[names.index()], dotted, node)
            }
            MatcherOp::PrefixIn(set) => {
                let text = self.text(node);
                program.prefixes[set.index()]
                    .iter()
                    .any(|prefix| text.starts_with(prefix.as_str()))
            }
            MatcherOp::Regex(regex) => self.linter.matches_regex(regex, self.text(node)),
            MatcherOp::NthChild {
                step,
                offset,
                of,
                from_end,
            } => self.nth_child((step, offset), of, from_end, node),
            MatcherOp::Has { then, stop, field } => {
                self.attempt(|eval| eval.has(then, stop, field, node))
            }
            MatcherOp::Inside { then, stop, field } => {
                self.attempt(|eval| eval.inside(then, stop, field, node))
            }
            MatcherOp::Precedes { then, stop } => {
                self.attempt(|eval| eval.sibling(then, stop, Side::After, node).is_some())
            }
            MatcherOp::Follows { then, stop } => {
                self.attempt(|eval| eval.sibling(then, stop, Side::Before, node).is_some())
            }
            MatcherOp::All(members) => self.attempt(|eval| {
                members
                    .of(&program.operands)
                    .iter()
                    .all(|member| eval.passes(*member, node))
            }),
            MatcherOp::Any(members) => members
                .of(&program.operands)
                .iter()
                .any(|member| self.passes(*member, node)),
            MatcherOp::Not(op) => {
                let mark = self.env().mark();
                let result = self.passes(op, node);
                self.env().undo(mark);
                !result
            }
            MatcherOp::Where { then, checks } => self.attempt(|eval| {
                if !eval.passes(then, node) {
                    return false;
                }
                let scope = eval.env().current();
                let mut bound = Vec::new();
                for check in checks.of(&program.checks) {
                    if let Some(node) = eval.env().one(scope, check.capture) {
                        bound.push((check.test, node));
                    }
                }
                bound
                    .into_iter()
                    .all(|(test, node)| eval.passes(test, node))
            }),
            MatcherOp::Call(call) => self.passes(program.calls[call.index()], node),
            MatcherOp::Scope(op) => self.passes_alone(op, node),
            MatcherOp::Template { body, exports } => {
                let exports = &program.capture_sets[exports.index()];
                self.attempt(|eval| eval.template(body, exports, node))
            }
            MatcherOp::Argument { test, exports } => {
                let exports = &program.capture_sets[exports.index()];
                self.attempt(|eval| eval.argument(test, exports, node))
            }
        }
    }

    fn template(&mut self, body: OpId, exports: &[CaptureId], node: u32) -> bool {
        let entered = self.env().enter(true);
        let arguments = self.env().argument_scope();
        if !self.passes(body, node) {
            self.env().undo(Env::mark_of(entered));
            self.env().leave(entered);
            return false;
        }
        let mut bound = Vec::new();
        if let Some(arguments) = arguments {
            for capture in exports {
                if let Some(node) = self.env().one(arguments, *capture) {
                    bound.push((*capture, Value::One(node)));
                } else if let Some((first, count)) = self.env().many(arguments, *capture)
                    && count > 0
                {
                    bound.push((*capture, Value::Many { first, count }));
                }
            }
        }
        self.env().leave(entered);
        bound
            .into_iter()
            .all(|(capture, value)| self.bind(capture, value))
    }

    fn argument(&mut self, test: OpId, exports: &[CaptureId], node: u32) -> bool {
        let Some(arguments) = self.env().argument_scope() else {
            return self.passes(test, node);
        };
        let mark = self.env().mark();
        let template = self.env().switch(arguments);
        let result = self.passes(test, node);
        self.env().switch(template);
        if result {
            self.env().export_only(arguments, mark, exports);
        }
        result
    }

    fn text_in(&self, set: &TextSet, node: u32) -> bool {
        let atom = if self.view.node(node).child_count == 0 {
            self.atom(node)
        } else {
            let length = self.view.node(node).len();
            if length < set.shortest as usize || length > set.longest as usize {
                return false;
            }
            self.program.atoms.get(self.text(node))
        };
        set.members.binary_search(&atom).is_ok()
    }

    fn tail_in(&self, set: &TextSet, dotted: bool, node: u32) -> bool {
        if self.view.node(node).kind == SynKind::Identifier {
            return !dotted && set.members.binary_search(&self.atom(node)).is_ok();
        }
        let text = self.text(node).as_bytes();
        let from = text.len().saturating_sub(set.longest as usize + 1);
        let tail = match memchr::memrchr(b'.', &text[from..]) {
            Some(dot) => &text[from + dot + 1..],
            None if !dotted && from == 0 => text,
            None => return false,
        };
        std::str::from_utf8(tail).is_ok_and(|tail| {
            let atom = self.program.atoms.get(tail);
            set.members.binary_search(&atom).is_ok()
        })
    }

    fn nth_child(
        &mut self,
        (step, offset): (i32, i32),
        of: Option<OpId>,
        from_end: bool,
        node: u32,
    ) -> bool {
        let view = self.view;
        let Some(parent) = view.node(node).parent() else {
            return false;
        };
        let (mut before, mut total) = (None, 0_i64);
        for sibling in view.children(parent) {
            if !view.node(sibling).is_named() {
                continue;
            }
            if let Some(of) = of {
                let mark = self.env().mark();
                let counts = self.passes(of, sibling);
                self.env().undo(mark);
                if !counts {
                    continue;
                }
            }
            if sibling == node {
                before = Some(total);
                if !from_end {
                    break;
                }
            }
            total += 1;
        }
        let Some(before) = before else { return false };
        let position = if from_end { total - before } else { before + 1 };
        let (step, rest) = (i64::from(step), position - i64::from(offset));
        let result = if step == 0 {
            rest == 0
        } else {
            rest / step >= 0 && rest % step == 0
        };
        if result && let Some(of) = of {
            self.passes(of, node);
        }
        result
    }

    fn stops(&mut self, stop: Stop, node: u32) -> bool {
        match stop {
            Stop::Neighbor => true,
            Stop::End => false,
            Stop::At(rule) => self.passes_alone(rule, node),
        }
    }

    fn inside(&mut self, then: OpId, stop: Stop, field: Option<FieldId>, node: u32) -> bool {
        let mut child = node;
        while let Some(parent) = self.view.node(child).parent() {
            let in_field = field.is_none_or(|field| self.view.node(child).field.id() == field.0);
            if in_field && self.passes(then, parent) {
                return true;
            }
            if self.stops(stop, parent) {
                return false;
            }
            child = parent;
        }
        false
    }

    /// The nearest sibling of `node` on `side` that passes `then`.
    pub(crate) fn sibling(
        &mut self,
        then: OpId,
        stop: Stop,
        side: Side,
        mut node: u32,
    ) -> Option<u32> {
        loop {
            node = match side {
                Side::Before => self.view.node(node).previous_sibling()?,
                Side::After => self.view.next_sibling(node)?,
            };
            if self.passes(then, node) {
                return Some(node);
            }
            if self.stops(stop, node) {
                return None;
            }
        }
    }

    fn has(&mut self, then: OpId, stop: Stop, field: Option<FieldId>, node: u32) -> bool {
        let view = self.view;
        if let Some(field) = field {
            return view
                .children(node)
                .filter(|child| view.node(*child).field.id() == field.0)
                .any(|child| match stop {
                    Stop::Neighbor => self.passes(then, child),
                    Stop::End => self.any_in(then, child, view.node(child).after),
                    Stop::At(rule) => {
                        self.passes(then, child)
                            || !self.passes_alone(rule, child)
                                && view.children(child).any(|inner| self.passes(then, inner))
                    }
                });
        }
        let end = view.node(node).after;
        match stop {
            Stop::Neighbor => view.children(node).any(|child| self.passes(then, child)),
            Stop::End => self.any_in(then, node + 1, end),
            Stop::At(rule) => {
                let mut next = node + 1;
                while next < end {
                    if self.passes(then, next) {
                        return true;
                    }
                    let inner = view.node(next);
                    next = if inner.child_count == 0 || self.passes_alone(rule, next) {
                        inner.after
                    } else {
                        next + 1
                    };
                }
                false
            }
        }
    }

    /// Whether a node of `from..to` passes `op`.
    fn any_in(&mut self, op: OpId, from: u32, to: u32) -> bool {
        let kinds = self.program.infos[op.index()].kinds;
        let kinds = self.program.kind_sets[kinds.index()];
        (from..to).any(|node| kinds.contains(self.kind(node)) && self.passes(op, node))
    }

    /// Whether two nodes hold the same code.
    fn same(&self, a: u32, b: u32) -> bool {
        if a == b {
            return true;
        }
        let (left, right) = (self.view.node(a), self.view.node(b));
        if !left.has_named_child() || !right.has_named_child() {
            return self.text(a) == self.text(b);
        }
        left.kind == right.kind
            && left.child_count == right.child_count
            && self
                .view
                .children(a)
                .zip(self.view.children(b))
                .all(|(a, b)| self.same(a, b))
    }

    fn named_siblings(&self, first: u32, count: u32) -> impl Iterator<Item = u32> + '_ {
        let mut next = first;
        (0..count)
            .map(move |_| {
                let node = next;
                next = self.view.node(node).after;
                node
            })
            .filter(|node| self.view.node(*node).is_named())
    }

    /// Gives `capture` a value, unless it holds other code already.
    fn bind(&mut self, capture: CaptureId, value: Value) -> bool {
        let scope = self.env().current();
        let agrees = match value {
            Value::One(node) => self
                .env()
                .one(scope, capture)
                .is_none_or(|known| self.same(known, node)),
            Value::Many { first, count } => {
                self.env()
                    .many(scope, capture)
                    .is_none_or(|(known, known_count)| {
                        let known = self.named_siblings(known, known_count);
                        let mut new = self.named_siblings(first, count);
                        let same = known.map(Some).all(|known| match (known, new.next()) {
                            (Some(known), Some(new)) => self.same(known, new),
                            _ => false,
                        });
                        same && new.next().is_none()
                    })
            }
        };
        if agrees {
            self.env().bind(capture, value);
        }
        agrees
    }

    /// Matches `$A` or `$_`.
    fn metavariable(&mut self, pattern: &PatternNode, node: u32) -> bool {
        match *pattern {
            PatternNode::Any { named } => !named || self.view.node(node).is_named(),
            PatternNode::Capture { capture, named } => {
                (!named || self.view.node(node).is_named()) && self.bind(capture, Value::One(node))
            }
            _ => false,
        }
    }

    fn fit(&mut self, pattern: &PatternNode, node: u32) -> Fit {
        let candidate = self.view.node(node);
        match pattern {
            PatternNode::Leaf { kind, named, text } => {
                let same_text = || {
                    if candidate.child_count == 0 {
                        self.atom(node) == *text
                    } else {
                        self.text(node) == self.program.atoms.text(*text)
                    }
                };
                if *kind == kind_of(candidate.kind) && (!named || same_text()) {
                    Fit::Yes
                } else if candidate.is_extra() || !candidate.is_named() {
                    Fit::Skip
                } else {
                    Fit::No
                }
            }
            PatternNode::Node { kind, children } => {
                if *kind == kind_of(candidate.kind)
                    && self.fit_children(children, node + 1, candidate.child_count)
                {
                    Fit::Yes
                } else {
                    Fit::No
                }
            }
            PatternNode::Rest { .. } => Fit::No,
            PatternNode::Capture { .. } | PatternNode::Any { .. } => {
                if candidate.is_extra() {
                    Fit::Skip
                } else if self.metavariable(pattern, node) {
                    Fit::Yes
                } else {
                    Fit::No
                }
            }
        }
    }

    fn bind_rest(&mut self, capture: Option<CaptureId>, first: u32, count: u32) -> bool {
        capture.is_none_or(|capture| self.bind(capture, Value::Many { first, count }))
    }

    /// Matches the children of a pattern node with `left` siblings from `node` on. Comments and
    /// punctuation that the pattern does not name are left out, and so is everything after the
    /// last child of the pattern. The steps are those of `match_nodes_impl_recursive` in ast-grep.
    fn fit_children(&mut self, pattern: &[PatternNode], mut node: u32, mut left: u32) -> bool {
        let view = self.view;
        if left == 0 {
            return false;
        }
        let mut goals = pattern;
        while let Some(goal) = goals.first() {
            if let PatternNode::Rest { capture } = goal {
                goals = &goals[1..];
                let punctuation = goals
                    .iter()
                    .take_while(|goal| matches!(goal, PatternNode::Leaf { named: false, .. }))
                    .count();
                goals = &goals[punctuation..];
                let punctuation = u32::try_from(punctuation).unwrap_or(u32::MAX);
                let first = node;
                let Some(goal) = goals.first() else {
                    return self.bind_rest(*capture, first, left.saturating_sub(punctuation));
                };
                if matches!(goal, PatternNode::Rest { .. }) {
                    if left < 2 {
                        return false;
                    }
                    (node, left) = (view.node(node).after, left - 1);
                    if !self.bind_rest(*capture, first, 1_u32.saturating_sub(punctuation)) {
                        return false;
                    }
                    continue;
                }
                let mut count = 0_u32;
                loop {
                    let mark = self.env().mark();
                    let fits = matches!(self.fit(goal, node), Fit::Yes);
                    self.env().undo(mark);
                    if fits {
                        break;
                    }
                    count += 1;
                    if left < 2 {
                        return false;
                    }
                    (node, left) = (view.node(node).after, left - 1);
                }
                if !self.bind_rest(*capture, first, count.saturating_sub(punctuation)) {
                    return false;
                }
            }
            loop {
                if left == 0 {
                    return goals
                        .iter()
                        .all(|goal| matches!(goal, PatternNode::Rest { .. }));
                }
                let fit = self.fit(&goals[0], node);
                if matches!(fit, Fit::No) {
                    return false;
                }
                (node, left) = (view.node(node).after, left - 1);
                if matches!(fit, Fit::Yes) {
                    break;
                }
            }
            goals = &goals[1..];
            if left == 0 {
                return goals.is_empty();
            }
        }
        true
    }
}
