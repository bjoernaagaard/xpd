//! The tables of a compiled set of rules.

use std::borrow::Cow;

use xpd_wire::Severity;

/// A position in [`RuleProgram::ops`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OpId(pub u32);

/// A run of [`RuleProgram::operands`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OpRange {
    pub start: u32,
    pub len: u32,
}

/// A position in [`RuleProgram::patterns`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PatternId(pub u32);

/// A position in [`RuleProgram::text_sets`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TextSetId(pub u32);

/// A position in [`RuleProgram::regexes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RegexId(pub u32);

/// The kind of a syntax node. The compiler and the executor share one numbering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KindId(pub u16);

/// The field that a syntax node has in its parent. The numbering is shared as in [`KindId`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FieldId(pub u16);

/// A metavariable of one document, such as `$DF`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Capture(pub u16);

/// How far a relational test looks from its node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stop {
    /// The nearest node only.
    Neighbor,
    /// As far as the tree goes.
    End,
    /// Up to and including the first node that matches.
    At(OpId),
}

/// One test of a node. Tests refer to each other by [`OpId`], so rules can share them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MatcherOp {
    All(OpRange),
    Any(OpRange),
    Not(OpId),
    Kind(KindId),
    Pattern(PatternId),
    /// The text of the node is in the set.
    TextIn(TextSetId),
    /// The last dotted part of the text of the node is in the set.
    TailIn(TextSetId),
    Regex(RegexId),
    /// The node is at `step * n + offset` among its siblings that match `of`, for some `n >= 0`.
    NthChild {
        step: i32,
        offset: i32,
        of: Option<OpId>,
        from_end: bool,
    },
    Has {
        then: OpId,
        stop: Stop,
        field: Option<FieldId>,
    },
    Inside {
        then: OpId,
        stop: Stop,
        field: Option<FieldId>,
    },
    Follows {
        then: OpId,
        stop: Stop,
    },
    Precedes {
        then: OpId,
        stop: Stop,
    },
    /// The text bound to `capture` passes `then`.
    Where {
        capture: Capture,
        then: OpId,
    },
}

/// What a node needs before the executor tries a document on it. The executor looks anchors up in
/// a table, so the cost of a file does not grow with the number of rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Anchor {
    /// A call whose function ends in one of these names.
    CallTail(TextSetId),
    /// An attribute with one of these names.
    Attribute(TextSetId),
    /// A keyword argument with one of these names.
    Keyword(TextSetId),
    /// An import of one of these modules.
    Import(TextSetId),
    /// Any node of this kind.
    Kind(KindId),
}

/// What a rule document says about itself, apart from what it matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleMeta {
    pub pack: Cow<'static, str>,
    pub name: Cow<'static, str>,
    /// The position of the document in its rule file, from 0.
    pub document: u32,
    pub severity: Severity,
    pub message: Cow<'static, str>,
    pub note: Option<Cow<'static, str>>,
    /// The first library version that the document applies to.
    pub since: Option<Cow<'static, str>>,
    /// The first library version that the document no longer applies to.
    pub until: Option<Cow<'static, str>>,
}

/// One compiled rule document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleDocument {
    pub meta: RuleMeta,
    /// The document is tried on a node that fits any of these.
    pub anchors: Cow<'static, [Anchor]>,
    pub matcher: OpId,
}

/// Every table that an executor needs to run a set of rules.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuleProgram {
    pub documents: Cow<'static, [RuleDocument]>,
    pub ops: Cow<'static, [MatcherOp]>,
    /// The members of each [`MatcherOp::All`] and [`MatcherOp::Any`].
    pub operands: Cow<'static, [OpId]>,
    /// The source text of each pattern.
    pub patterns: Cow<'static, [Cow<'static, str>]>,
    /// Each set in ascending order, so that a lookup can bisect it.
    pub text_sets: Cow<'static, [Cow<'static, [Cow<'static, str>]>]>,
    pub regexes: Cow<'static, [Cow<'static, str>]>,
}
