//! Finds out where each document can match, so that the executor tries few of them.

use std::collections::BTreeMap;

use rustc_hash::FxHashMap;
use xpd_python::SynKind;
use xpd_rule_ir::{
    AnchorEntry, AtomId, Check, DocumentId, FieldId, KindId, KindSet, MatcherOp, OpId, PatternNode,
    Run, Stop, TextSetId,
};

use crate::pattern::kind_number;
use crate::share::{Shared, number};

/// The atoms that the anchor of a node can be. `None` when it can be anything.
type Anchors = Option<Vec<AtomId>>;
/// Sets of atoms. A file that matches holds an atom of each.
type Required = Vec<Vec<AtomId>>;

/// A set with more atoms than this says little about a file.
const MAX_REQUIRED_ATOMS: usize = 64;
/// How many sets a document checks before it runs.
const MAX_REQUIRED: usize = 6;

fn kind_set(kinds: &[SynKind]) -> KindSet {
    kinds.iter().map(|kind| kind_number(*kind)).collect()
}

/// Kinds whose source text never ends with a trailing comment or prose node, so a trailing
/// `(^|\.)<ident>$` (excluding Python float suffixes) must appear as a standalone leaf atom.
fn tail_safe_kinds() -> KindSet {
    kind_set(&[
        SynKind::Identifier,
        SynKind::Attribute,
        SynKind::DottedName,
        SynKind::RelativeImport,
        SynKind::AliasedImport,
        SynKind::ImportStatement,
        SynKind::ImportFromStatement,
        SynKind::FutureImportStatement,
        SynKind::WildcardImport,
        SynKind::Call,
        SynKind::Subscript,
        SynKind::Slice,
        SynKind::KeywordArgument,
        SynKind::ArgumentList,
        SynKind::Parameters,
        SynKind::LambdaParameters,
        SynKind::DefaultParameter,
        SynKind::TypedParameter,
        SynKind::TypedDefaultParameter,
        SynKind::ListSplat,
        SynKind::DictionarySplat,
        SynKind::ListSplatPattern,
        SynKind::DictionarySplatPattern,
        SynKind::List,
        SynKind::Tuple,
        SynKind::Set,
        SynKind::Dictionary,
        SynKind::Pair,
        SynKind::ParenthesizedExpression,
        SynKind::ListComprehension,
        SynKind::DictionaryComprehension,
        SynKind::SetComprehension,
        SynKind::GeneratorExpression,
        SynKind::ForInClause,
        SynKind::IfClause,
        SynKind::ConditionalExpression,
        SynKind::Lambda,
        SynKind::NamedExpression,
        SynKind::BinaryOperator,
        SynKind::UnaryOperator,
        SynKind::BooleanOperator,
        SynKind::NotOperator,
        SynKind::ComparisonOperator,
        SynKind::Await,
        SynKind::Yield,
        SynKind::Assignment,
        SynKind::AugmentedAssignment,
        SynKind::ExpressionStatement,
        SynKind::ExpressionList,
        SynKind::PatternList,
        SynKind::AsPattern,
        SynKind::AsPatternTarget,
        SynKind::Type,
        SynKind::GenericType,
        SynKind::UnionType,
        SynKind::SplatType,
        SynKind::ConstrainedType,
        SynKind::MemberType,
        SynKind::Integer,
        SynKind::Float,
        SynKind::True,
        SynKind::False,
        SynKind::NoneLiteral,
        SynKind::String,
        SynKind::ConcatenatedString,
        SynKind::Ellipsis,
        SynKind::Interpolation,
    ])
}

/// Whether `field` only ever holds direct children whose kinds are in [`tail_safe_kinds`].
fn is_tail_safe_field(field: FieldId) -> bool {
    const SAFE_FIELDS: &[&str] = &[
        "alias",
        "argument",
        "arguments",
        "attribute",
        "cause",
        "condition",
        "expression",
        "function",
        "guard",
        "key",
        "left",
        "module_name",
        "name",
        "object",
        "operator",
        "operators",
        "parameters",
        "return_type",
        "right",
        "subject",
        "subscript",
        "superclasses",
        "type",
        "type_conversion",
        "type_parameters",
        "value",
    ];
    SAFE_FIELDS
        .iter()
        .any(|name| xpd_python::field_id(name).map(|id| FieldId(id.id())) == Some(field))
}

fn is_word(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// Whether `text` is a valid Python identifier leaf token without whitespace or punctuation.
fn is_ident(text: &str) -> bool {
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first == '_' || first.is_alphabetic()) && chars.all(|ch| ch == '_' || ch.is_alphanumeric())
}

/// Whether `text` could appear right after `.` inside a single Python float or imaginary literal
/// token (such as `1.j` or `1.e5`), where the suffix is not a separate leaf token.
fn is_float_tail(text: &str) -> bool {
    let bytes = text.as_bytes();
    if matches!(bytes, [b'j' | b'J']) {
        return true;
    }
    let Some((b'e' | b'E', rest)) = bytes.split_first() else {
        return false;
    };
    let digits = rest
        .strip_suffix(b"j")
        .or_else(|| rest.strip_suffix(b"J"))
        .unwrap_or(rest);
    !digits.is_empty()
        && digits
            .iter()
            .all(|byte| byte.is_ascii_digit() || *byte == b'_')
}

fn merged(sets: impl IntoIterator<Item = Vec<AtomId>>) -> Vec<AtomId> {
    let mut all: Vec<AtomId> = sets.into_iter().flatten().collect();
    all.sort_unstable();
    all.dedup();
    all
}

/// Whether a node of `kind` ends with its anchor.
fn ends_with_anchor(kind: KindId) -> bool {
    [SynKind::Identifier, SynKind::Attribute, SynKind::DottedName]
        .into_iter()
        .any(|named| kind == kind_number(named))
}

/// Whether the anchor of a node of `kind` is that of the first child.
fn borrows_anchor(kind: KindId) -> bool {
    kind == kind_number(SynKind::Call) || kind == kind_number(SynKind::Subscript)
}

impl Shared {
    /// Fills the tables that lead from a node to the documents to try on it.
    pub(crate) fn dispatch(&mut self) {
        let mut by_anchor: BTreeMap<(KindId, AtomId), Vec<DocumentId>> = BTreeMap::new();
        let mut by_kind = vec![Vec::new(); SynKind::ALL.len()];
        let mut runs: FxHashMap<Vec<AtomId>, Run> = FxHashMap::default();
        for index in 0..self.program.documents.len() {
            let id = DocumentId(number(index));
            let matcher = self.program.documents[index].matcher;
            let kinds = self.facts(matcher).kinds.unwrap_or(KindSet::ALL);
            for (number, by_kind) in (0..).zip(&mut by_kind) {
                let kind = KindId(number);
                if !kinds.contains(kind) {
                    continue;
                }
                match self.anchors(matcher, kind, &[]) {
                    None => by_kind.push(id),
                    Some(anchors) => {
                        for anchor in anchors {
                            by_anchor.entry((kind, anchor)).or_default().push(id);
                        }
                    }
                }
            }
            let mut required = self.required(matcher, None, &[]);
            required.sort_by_key(Vec::len);
            required.dedup();
            required.retain(|atoms| atoms.len() < MAX_REQUIRED_ATOMS);
            required.truncate(MAX_REQUIRED);
            let table = &mut self.program.required;
            self.program.documents[index].required = required
                .into_iter()
                .map(|atoms| {
                    *runs.entry(atoms).or_insert_with_key(|atoms| {
                        let start = number(table.len());
                        table.extend(atoms);
                        Run {
                            start,
                            len: number(atoms.len()),
                        }
                    })
                })
                .collect();
        }
        let dispatch = &mut self.program.dispatch;
        let mut runs: FxHashMap<Vec<DocumentId>, Run> = FxHashMap::default();
        let mut run = |documents: Vec<DocumentId>| {
            *runs.entry(documents).or_insert_with_key(|documents| {
                let start = number(dispatch.len());
                dispatch.extend(documents);
                Run {
                    start,
                    len: number(documents.len()),
                }
            })
        };
        self.program.by_kind = by_kind.into_iter().map(&mut run).collect();
        self.program.by_anchor = by_anchor
            .into_iter()
            .map(|((kind, anchor), documents)| AnchorEntry {
                kind,
                anchor,
                documents: run(documents),
            })
            .collect();
    }

    /// The anchor identifier of each text in `set` for a node whose kind ends with an
    /// identifier leaf (`identifier`, `attribute`, or `dotted_name`). Returns `None` if any
    /// member's trailing segment is not a bare identifier, falling back safely to kind dispatch.
    fn anchor_tails(&mut self, set: TextSetId) -> Anchors {
        let members: Vec<String> = self.program.text_sets[set.index()]
            .members
            .iter()
            .map(|member| self.program.atoms.text(*member).to_owned())
            .collect();
        let atoms = &mut self.program.atoms;
        let mut found = Vec::with_capacity(members.len());
        for text in members {
            let tail = text.rsplit('.').next().unwrap_or_default().trim();
            if !is_ident(tail) {
                return None;
            }
            found.push(atoms.intern(tail));
        }
        Some(merged([found]))
    }

    /// The last dotted part of each text of a set, and with `whole` the texts themselves.
    fn tails(&mut self, set: TextSetId, whole: bool) -> Vec<AtomId> {
        let atoms = &mut self.program.atoms;
        let mut found = Vec::new();
        for member in &self.program.text_sets[set.index()].members {
            let text = atoms.text(*member).to_owned();
            let tail = text.rsplit('.').next().unwrap_or_default();
            found.push(atoms.intern(tail));
            if whole {
                found.push(*member);
            }
            if !is_word(tail) {
                found.push(AtomId::NO_ANCHOR);
            }
        }
        merged([found])
    }

    /// The anchors that a node of `kind` can have when it passes `op`. `checks` are the
    /// constraints on the metavariables of the scope.
    fn anchors(&mut self, op: OpId, kind: KindId, checks: &[Check]) -> Anchors {
        if self
            .facts(op)
            .kinds
            .is_some_and(|kinds| !kinds.contains(kind))
        {
            return Some(Vec::new());
        }
        match self.program.ops[op.index()] {
            MatcherOp::All(members) => {
                let mut best: Anchors = None;
                for member in members.of(&self.program.operands).to_vec() {
                    if let Some(anchors) = self.anchors(member, kind, checks)
                        && best.as_ref().is_none_or(|best| anchors.len() < best.len())
                    {
                        best = Some(anchors);
                    }
                }
                best
            }
            MatcherOp::Any(members) => {
                let members = members.of(&self.program.operands).to_vec();
                let anchors: Option<Vec<_>> = members
                    .into_iter()
                    .map(|member| self.anchors(member, kind, checks))
                    .collect();
                anchors.map(merged)
            }
            MatcherOp::TextIn(set) | MatcherOp::TailIn { names: set, .. }
                if ends_with_anchor(kind) =>
            {
                self.anchor_tails(set)
            }
            MatcherOp::Has {
                then,
                stop: Stop::Neighbor,
                field: Some(field),
            } => {
                let is = |parent: SynKind, name: &str| {
                    kind == kind_number(parent)
                        && xpd_python::field_id(name).map(|id| FieldId(id.id())) == Some(field)
                };
                if is(SynKind::Call, "function") || is(SynKind::Subscript, "value") {
                    self.borrowed_anchors(then, checks)
                } else if is(SynKind::Attribute, "attribute")
                    || is(SynKind::KeywordArgument, "name")
                {
                    self.anchors(then, kind_number(SynKind::Identifier), checks)
                } else {
                    None
                }
            }
            MatcherOp::Pattern(pattern) => {
                let node = self.program.patterns[pattern.index()].node.clone();
                self.pattern_anchors(&node, kind, checks)
            }
            MatcherOp::Where { then, checks } => {
                let checks = checks.of(&self.program.checks).to_vec();
                self.anchors(then, kind, &checks)
            }
            MatcherOp::Scope(op)
            | MatcherOp::Template { body: op, .. }
            | MatcherOp::Argument { test: op, .. } => self.anchors(op, kind, &[]),
            _ => None,
        }
    }

    /// The anchors of a call or subscript whose first child passes `op`.
    fn borrowed_anchors(&mut self, op: OpId, checks: &[Check]) -> Anchors {
        let names = kind_set(&[SynKind::Identifier, SynKind::Attribute]);
        let mut all = Vec::new();
        for kind in names.iter() {
            all.push(self.anchors(op, kind, checks)?);
        }
        let others = self
            .facts(op)
            .kinds
            .is_none_or(|kinds| !kinds.difference(names).is_empty());
        if others {
            all.push(vec![AtomId::NO_ANCHOR]);
        }
        Some(merged(all))
    }

    fn pattern_anchors(&mut self, node: &PatternNode, kind: KindId, checks: &[Check]) -> Anchors {
        let identifier = kind_number(SynKind::Identifier);
        let check = |capture| {
            let mut checks = checks.iter();
            checks
                .find(|check| check.capture == capture)
                .map(|check| check.test)
        };
        match node {
            PatternNode::Leaf { text, .. } if kind == identifier => Some(vec![*text]),
            PatternNode::Capture { capture, .. } => self.anchors(check(*capture)?, kind, checks),
            PatternNode::Node { children, .. } if ends_with_anchor(kind) => {
                self.pattern_anchors(children.last()?, identifier, checks)
            }
            PatternNode::Node { children, .. } if kind == kind_number(SynKind::KeywordArgument) => {
                self.pattern_anchors(children.first()?, identifier, checks)
            }
            PatternNode::Node { children, .. } if borrows_anchor(kind) => match children.first()? {
                PatternNode::Capture { capture, .. } => {
                    self.borrowed_anchors(check(*capture)?, checks)
                }
                first @ (PatternNode::Leaf { kind, .. } | PatternNode::Node { kind, .. }) => {
                    if ends_with_anchor(*kind) {
                        self.pattern_anchors(first, *kind, checks)
                    } else {
                        Some(vec![AtomId::NO_ANCHOR])
                    }
                }
                PatternNode::Any { .. } | PatternNode::Rest { .. } => None,
            },
            _ => None,
        }
    }

    /// What a file must hold when a node in it passes `op`. `kinds` are the kinds that the node
    /// can have as far as the caller knows.
    fn required(&mut self, op: OpId, kinds: Option<KindSet>, checks: &[Check]) -> Required {
        let kinds = match (kinds, self.facts(op).kinds) {
            (Some(outer), Some(own)) => Some(outer.intersection(own)),
            (outer, own) => outer.or(own),
        };
        match self.program.ops[op.index()] {
            MatcherOp::All(members) => {
                let members = members.of(&self.program.operands).to_vec();
                members
                    .into_iter()
                    .flat_map(|member| self.required(member, kinds, checks))
                    .collect()
            }
            MatcherOp::Any(members) => {
                let members = members.of(&self.program.operands).to_vec();
                let smallest: Option<Vec<_>> = members
                    .into_iter()
                    .map(|member| {
                        let required = self.required(member, kinds, checks);
                        required.into_iter().min_by_key(Vec::len)
                    })
                    .collect();
                smallest.map(merged).into_iter().collect()
            }
            MatcherOp::TextIn(set) => {
                let members = &self.program.text_sets[set.index()].members;
                let words = members.iter().all(|member| {
                    let text = self.program.atoms.text(*member);
                    text.split('.').all(is_word)
                });
                if words {
                    vec![self.tails(set, true)]
                } else {
                    Vec::new()
                }
            }
            MatcherOp::TailIn { names, .. }
                if kinds.is_some_and(|kinds| {
                    !kinds.is_empty() && kinds.difference(tail_safe_kinds()).is_empty()
                }) && self.program.text_sets[names.index()]
                    .members
                    .iter()
                    .all(|member| {
                        let text = self.program.atoms.text(*member);
                        is_ident(text) && !is_float_tail(text)
                    }) =>
            {
                vec![self.tails(names, false)]
            }
            MatcherOp::Inside { then, .. }
            | MatcherOp::Precedes { then, .. }
            | MatcherOp::Follows { then, .. } => self.required(then, None, checks),
            MatcherOp::Has { then, stop, field } => {
                let child_kinds = match (stop, field) {
                    (Stop::Neighbor, Some(field)) if is_tail_safe_field(field) => {
                        Some(tail_safe_kinds())
                    }
                    _ => None,
                };
                self.required(then, child_kinds, checks)
            }
            MatcherOp::Pattern(pattern) => {
                let node = self.program.patterns[pattern.index()].node.clone();
                let mut required = Vec::new();
                self.pattern_required(&node, checks, &mut required);
                required
            }
            MatcherOp::Where { then, checks } => {
                let checks = checks.of(&self.program.checks).to_vec();
                self.required(then, kinds, &checks)
            }
            MatcherOp::Scope(op)
            | MatcherOp::Template { body: op, .. }
            | MatcherOp::Argument { test: op, .. } => self.required(op, kinds, &[]),
            _ => Vec::new(),
        }
    }

    fn pattern_required(&mut self, node: &PatternNode, checks: &[Check], required: &mut Required) {
        match node {
            PatternNode::Leaf { kind, text, .. } if *kind == kind_number(SynKind::Identifier) => {
                required.push(vec![*text]);
            }
            PatternNode::Node { children, .. } => {
                for child in children {
                    self.pattern_required(child, checks, required);
                }
            }
            PatternNode::Capture { capture, .. } => {
                if let Some(check) = checks.iter().find(|check| check.capture == *capture) {
                    required.extend(self.required(check.test, None, checks));
                }
            }
            _ => {}
        }
    }
}
