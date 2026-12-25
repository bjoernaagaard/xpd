//! Gives equal operations, sets and patterns one place in the program.

use std::hash::Hash;

use rustc_hash::FxHashMap;
use xpd_rule_ir::{
    CaptureId, CaptureSetId, Check, KindSet, KindSetId, MatcherOp, MemoId, OpId, OpInfo, Pattern,
    PatternId, PatternNode, PrefixSetId, RegexId, RuleProgram, Run, Stop, TextPattern, TextSet,
    TextSetId,
};

/// What the compiler knows about an operation.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Facts {
    /// See [`OpInfo::kinds`].
    pub(crate) kinds: Option<KindSet>,
    /// Whether the operation reads or writes the metavariables of the current scope.
    pub(crate) binds: bool,
    /// How long the operation takes, next to the others.
    pub(crate) cost: u32,
}

/// An operation that costs less than this runs before the operations with metavariables.
const CHEAP: u32 = 13;

/// The program so far, with an index of what it holds.
#[derive(Default)]
pub(crate) struct Shared {
    pub(crate) program: RuleProgram,
    pub(crate) facts: Vec<Facts>,
    ops: FxHashMap<MatcherOp, OpId>,
    operands: FxHashMap<Vec<OpId>, Run>,
    checks: FxHashMap<Vec<Check>, Run>,
    captures: FxHashMap<String, CaptureId>,
    capture_sets: FxHashMap<Vec<CaptureId>, CaptureSetId>,
    kind_sets: FxHashMap<KindSet, KindSetId>,
    patterns: FxHashMap<Pattern, PatternId>,
    text_sets: FxHashMap<Vec<String>, TextSetId>,
    prefixes: FxHashMap<Vec<String>, PrefixSetId>,
    regexes: FxHashMap<TextPattern, RegexId>,
}

pub(crate) fn number(position: usize) -> u32 {
    u32::try_from(position).expect("a program has less than 2^32 parts")
}

/// The position of `value` in `table`, which gets it when it is new.
fn intern<K: Hash + Eq + Clone, V: Copy, T>(
    index: &mut FxHashMap<K, V>,
    table: &mut Vec<T>,
    key: K,
    id: impl FnOnce(u32) -> V,
    value: impl FnOnce(K) -> T,
) -> V {
    if let Some(known) = index.get(&key) {
        return *known;
    }
    let new = id(number(table.len()));
    table.push(value(key.clone()));
    index.insert(key, new);
    new
}

fn intern_run<T: Hash + Eq + Copy>(
    index: &mut FxHashMap<Vec<T>, Run>,
    table: &mut Vec<T>,
    items: Vec<T>,
) -> Run {
    *index.entry(items).or_insert_with_key(|items| {
        let start = number(table.len());
        table.extend(items);
        Run {
            start,
            len: number(items.len()),
        }
    })
}

fn binds(node: &PatternNode) -> bool {
    match node {
        PatternNode::Capture { .. } | PatternNode::Rest { capture: Some(_) } => true,
        PatternNode::Node { children, .. } => children.iter().any(binds),
        PatternNode::Any { .. }
        | PatternNode::Rest { capture: None }
        | PatternNode::Leaf { .. } => false,
    }
}

impl Shared {
    pub(crate) fn facts(&self, op: OpId) -> Facts {
        self.facts[op.index()]
    }

    pub(crate) fn capture(&mut self, name: &str) -> CaptureId {
        intern(
            &mut self.captures,
            &mut self.program.captures,
            name.to_owned(),
            |id| CaptureId(u16::try_from(id).expect("the rules use less than 65,536 names")),
            |name| name,
        )
    }

    fn kind_set(&mut self, kinds: KindSet) -> KindSetId {
        intern(
            &mut self.kind_sets,
            &mut self.program.kind_sets,
            kinds,
            |id| KindSetId(u16::try_from(id).expect("the rules use less than 65,536 sets")),
            |kinds| kinds,
        )
    }

    pub(crate) fn capture_set(&mut self, captures: Vec<CaptureId>) -> CaptureSetId {
        intern(
            &mut self.capture_sets,
            &mut self.program.capture_sets,
            captures,
            CaptureSetId,
            |captures| captures,
        )
    }

    pub(crate) fn pattern(&mut self, pattern: Pattern) -> PatternId {
        intern(
            &mut self.patterns,
            &mut self.program.patterns,
            pattern,
            PatternId,
            |pattern| pattern,
        )
    }

    pub(crate) fn regex(&mut self, pattern: TextPattern) -> RegexId {
        intern(
            &mut self.regexes,
            &mut self.program.regexes,
            pattern,
            RegexId,
            |pattern| pattern,
        )
    }

    pub(crate) fn prefixes(&mut self, mut prefixes: Vec<String>) -> PrefixSetId {
        prefixes.sort();
        prefixes.dedup();
        intern(
            &mut self.prefixes,
            &mut self.program.prefixes,
            prefixes,
            PrefixSetId,
            |prefixes| prefixes,
        )
    }

    pub(crate) fn text_set(&mut self, mut texts: Vec<String>) -> TextSetId {
        texts.sort();
        texts.dedup();
        let atoms = &mut self.program.atoms;
        intern(
            &mut self.text_sets,
            &mut self.program.text_sets,
            texts,
            TextSetId,
            |texts| {
                let mut members: Vec<_> = texts.iter().map(|text| atoms.intern(text)).collect();
                members.sort_unstable();
                let lengths = texts.iter().map(|text| number(text.len()));
                TextSet {
                    members,
                    shortest: lengths.clone().min().unwrap_or(0),
                    longest: lengths.max().unwrap_or(0),
                }
            },
        )
    }

    pub(crate) fn checks(&mut self, checks: Vec<Check>) -> Run {
        intern_run(&mut self.checks, &mut self.program.checks, checks)
    }

    fn stop_facts(&self, stop: Stop) -> (u32, bool) {
        match stop {
            Stop::Neighbor => (0, false),
            Stop::End => (40, false),
            Stop::At(op) => (30, self.facts(op).binds),
        }
    }

    /// The facts of `op`, and whether to keep its results for each node.
    fn facts_of(&self, op: MatcherOp) -> (Facts, bool) {
        let test = |kinds, binds, cost| Facts { kinds, binds, cost };
        match op {
            MatcherOp::Kind(kind) => (test(Some(std::iter::once(kind).collect()), false, 0), false),
            MatcherOp::KindIn(kinds) => (
                test(Some(self.program.kind_sets[kinds.index()]), false, 0),
                false,
            ),
            MatcherOp::Pattern(pattern) => {
                let pattern = &self.program.patterns[pattern.index()];
                let kind = match pattern.node {
                    PatternNode::Leaf { kind, .. } | PatternNode::Node { kind, .. } => Some(kind),
                    _ => pattern.root_kind,
                };
                let kinds = kind.map(|kind| std::iter::once(kind).collect());
                (test(kinds, binds(&pattern.node), 4), false)
            }
            MatcherOp::TextIn(_) => (test(None, false, 1), false),
            MatcherOp::TailIn { .. } | MatcherOp::PrefixIn(_) => (test(None, false, 2), false),
            MatcherOp::Regex(_) => (test(None, false, 12), true),
            MatcherOp::NthChild { of: None, .. } => (test(None, false, 3), false),
            MatcherOp::NthChild { of: Some(of), .. } => {
                let of = self.facts(of);
                let cost = of.cost.saturating_mul(2).saturating_add(3);
                (test(of.kinds, of.binds, cost), false)
            }
            MatcherOp::Has { then, stop, .. }
            | MatcherOp::Inside { then, stop, .. }
            | MatcherOp::Follows { then, stop }
            | MatcherOp::Precedes { then, stop } => {
                let then = self.facts(then);
                let (cost, binds) = self.stop_facts(stop);
                (
                    test(
                        None,
                        then.binds || binds,
                        then.cost.saturating_add(cost + 1),
                    ),
                    cost > 0,
                )
            }
            MatcherOp::All(members) => {
                let mut all = test(None, false, 0);
                for member in members.of(&self.program.operands) {
                    let member = self.facts(*member);
                    all.binds |= member.binds;
                    all.cost = all.cost.saturating_add(member.cost);
                    all.kinds = match (all.kinds, member.kinds) {
                        (Some(all), Some(member)) => Some(all.intersection(member)),
                        (all, member) => all.or(member),
                    };
                }
                (all, false)
            }
            MatcherOp::Any(members) => {
                let mut any = test(Some(KindSet::EMPTY), false, 0);
                for member in members.of(&self.program.operands) {
                    let member = self.facts(*member);
                    any.binds |= member.binds;
                    any.cost = any.cost.saturating_add(member.cost);
                    any.kinds = any
                        .kinds
                        .zip(member.kinds)
                        .map(|(any, member)| any.union(member));
                }
                (any, false)
            }
            MatcherOp::Not(op) => {
                let op = self.facts(op);
                (test(None, op.binds, op.cost), false)
            }
            MatcherOp::Where { then, checks } => {
                let checks = checks.of(&self.program.checks);
                let costs = checks.iter().map(|check| self.facts(check.test).cost);
                let cost = costs.fold(0, u32::saturating_add);
                let then = self.facts(then);
                (
                    test(then.kinds, true, then.cost.saturating_add(cost)),
                    false,
                )
            }
            MatcherOp::Call(_) => (test(None, true, 60), false),
            MatcherOp::Scope(op) => {
                let op = self.facts(op);
                (test(op.kinds, false, op.cost.saturating_add(2)), true)
            }
            MatcherOp::Template { body, .. } => {
                let body = self.facts(body);
                (test(body.kinds, true, body.cost.saturating_add(4)), false)
            }
            MatcherOp::Argument { test: op, .. } => {
                let op = self.facts(op);
                (test(op.kinds, true, op.cost.saturating_add(1)), false)
            }
        }
    }

    pub(crate) fn op(&mut self, op: MatcherOp) -> OpId {
        if let Some(known) = self.ops.get(&op) {
            return *known;
        }
        let (facts, keep) = self.facts_of(op);
        let id = self.push(op, facts, keep);
        self.ops.insert(op, id);
        id
    }

    /// An operation whose facts do not follow from its parts.
    pub(crate) fn push(&mut self, op: MatcherOp, facts: Facts, keep: bool) -> OpId {
        let id = OpId(number(self.program.ops.len()));
        let memo = (keep && !facts.binds).then(|| {
            self.program.memo_count += 1;
            MemoId(self.program.memo_count - 1)
        });
        self.program.ops.push(op);
        let kinds = self.kind_set(facts.kinds.unwrap_or(KindSet::ALL));
        self.program.infos.push(OpInfo { kinds, memo });
        self.facts.push(facts);
        id
    }

    /// The operation that all of `ops` pass. Tests without metavariables can run in any order, so
    /// the cheap ones come first and the dear ones last. The others keep their order.
    pub(crate) fn all(&mut self, ops: Vec<OpId>) -> OpId {
        let mut members = Vec::with_capacity(ops.len());
        for op in ops {
            match self.program.ops[op.index()] {
                MatcherOp::All(run) => members.extend(run.of(&self.program.operands)),
                _ => members.push(op),
            }
        }
        let (binding, mut free): (Vec<_>, Vec<_>) =
            members.into_iter().partition(|op| self.facts(*op).binds);
        free.sort_by_key(|op| (self.facts(*op).cost, *op));
        free.dedup();
        let cheap = free.partition_point(|op| self.facts(*op).cost < CHEAP);
        let dear = free.split_off(cheap);
        let mut members = free;
        members.extend(binding);
        members.extend(dear);
        if let [only] = members[..] {
            return only;
        }
        let run = intern_run(&mut self.operands, &mut self.program.operands, members);
        self.op(MatcherOp::All(run))
    }

    /// The operation that one of `ops` passes.
    pub(crate) fn any(&mut self, mut ops: Vec<OpId>) -> OpId {
        let kinds: Option<Vec<KindSet>> = ops
            .iter()
            .map(|op| match self.program.ops[op.index()] {
                MatcherOp::Kind(kind) => Some(std::iter::once(kind).collect()),
                MatcherOp::KindIn(kinds) => Some(self.program.kind_sets[kinds.index()]),
                _ => None,
            })
            .collect();
        if ops.iter().all(|op| !self.facts(*op).binds) {
            ops.sort_by_key(|op| (self.facts(*op).cost, *op));
            ops.dedup();
        }
        if let [only] = ops[..] {
            return only;
        }
        if let Some(kinds) = kinds {
            let kinds = kinds.into_iter().fold(KindSet::EMPTY, KindSet::union);
            let kinds = self.kind_set(kinds);
            return self.op(MatcherOp::KindIn(kinds));
        }
        let run = intern_run(&mut self.operands, &mut self.program.operands, ops);
        self.op(MatcherOp::Any(run))
    }
}
