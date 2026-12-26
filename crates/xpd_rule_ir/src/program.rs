//! The tables of a compiled set of rules.

use xpd_wire::Severity;

use crate::atoms::{AtomId, AtomTable};
use crate::fix::{Rewriter, TemplateFix};
use crate::kinds::{FieldId, KindId, KindSet};

macro_rules! ids {
    ($($(#[$doc:meta])* $name:ident($number:ty),)*) => {
        $(
            $(#[$doc])*
            #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
            pub struct $name(pub $number);

            impl $name {
                pub fn index(self) -> usize {
                    self.0 as usize
                }
            }
        )*
    };
}

ids! {
    /// A position in [`RuleProgram::ops`].
    OpId(u32),
    /// A position in [`RuleProgram::documents`].
    DocumentId(u32),
    /// A position in [`RuleProgram::packs`].
    PackId(u16),
    /// A position in [`RuleProgram::patterns`].
    PatternId(u32),
    /// A position in [`RuleProgram::kind_sets`].
    KindSetId(u16),
    /// A position in [`RuleProgram::text_sets`].
    TextSetId(u32),
    /// A position in [`RuleProgram::prefixes`].
    PrefixSetId(u32),
    /// A position in [`RuleProgram::regexes`].
    RegexId(u32),
    /// A position in [`RuleProgram::captures`]: a metavariable such as `$DF`.
    CaptureId(u16),
    /// A position in [`RuleProgram::capture_sets`].
    CaptureSetId(u32),
    /// A position in [`RuleProgram::calls`].
    CallId(u32),
    /// The results of one operation that depend on nothing but the node.
    MemoId(u32),
}

/// A run of one of the tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Run {
    pub start: u32,
    pub len: u32,
}

impl Run {
    pub fn of<T>(self, table: &[T]) -> &[T] {
        &table[self.start as usize..][..self.len as usize]
    }
}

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

/// One test of a node. Tests refer to each other by [`OpId`], and equal tests share one, so rules
/// share their results too.
///
/// A test reads and writes the metavariables of the current scope. When it fails, the scope is as
/// it was before.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MatcherOp {
    Kind(KindId),
    KindIn(KindSetId),
    Pattern(PatternId),
    /// The text of the node is in the set.
    TextIn(TextSetId),
    /// The last dotted part of the text of the node is in the set. With `dotted`, the text must
    /// have an earlier part.
    TailIn {
        names: TextSetId,
        dotted: bool,
    },
    /// The text of the node starts with one of these.
    PrefixIn(PrefixSetId),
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
    /// Every member of a run of [`RuleProgram::operands`] passes.
    All(Run),
    /// A member of a run of [`RuleProgram::operands`] passes.
    Any(Run),
    Not(OpId),
    /// `then` passes, and so does each check of a run of [`RuleProgram::checks`] on the node that
    /// its metavariable holds by then.
    Where {
        then: OpId,
        checks: Run,
    },
    /// A utility that refers to itself.
    Call(CallId),
    /// The test runs in a new scope, and its metavariables end with it.
    Scope(OpId),
    /// The body of a utility with arguments. It runs in a new scope, and its arguments in another
    /// one. The metavariables in `exports` move from the arguments to the current scope.
    Template {
        body: OpId,
        exports: CaptureSetId,
    },
    /// An argument of the enclosing [`MatcherOp::Template`]. The metavariables in `exports` stay in
    /// the scope of the arguments.
    Argument {
        test: OpId,
        exports: CaptureSetId,
    },
}

/// What the executor knows about an operation before it runs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpInfo {
    /// The operation fails on a node of any other kind.
    pub kinds: KindSetId,
    pub memo: Option<MemoId>,
}

/// A constraint: the node that `capture` holds must pass `test`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Check {
    pub capture: CaptureId,
    pub test: OpId,
}

/// A parsed code pattern.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Pattern {
    /// The kind that a pattern with a `selector` asks of the node.
    pub root_kind: Option<KindId>,
    pub node: PatternNode,
}

/// A node of a [`Pattern`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PatternNode {
    /// `$NAME`, or `$$NAME` when `named` is false and the node may be punctuation.
    Capture {
        capture: CaptureId,
        named: bool,
    },
    /// `$_NAME`.
    Any {
        named: bool,
    },
    /// `$$$` or `$$$NAME`: any number of nodes.
    Rest {
        capture: Option<CaptureId>,
    },
    /// A node without children. A kind without a name matches whatever its text.
    Leaf {
        kind: KindId,
        named: bool,
        text: AtomId,
    },
    Node {
        kind: KindId,
        children: Vec<Self>,
    },
}

/// A set of texts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextSet {
    /// In ascending order, so that a lookup can bisect it.
    pub members: Vec<AtomId>,
    /// The length of the shortest and the longest member.
    pub shortest: u32,
    pub longest: u32,
}

/// A regular expression that names too many texts for a [`TextSet`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TextPattern {
    pub pattern: String,
    /// When not empty, every match begins with one of these. An executor looks for them first,
    /// because building the expression costs more than most files do.
    pub literals: Vec<String>,
    /// Whether every match begins at the start of the text.
    pub anchored: bool,
}

/// One compiled rule document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleDocument {
    pub pack: PackId,
    /// The id of the rule in its pack.
    pub rule: String,
    /// The position of the document in its rule file, from 0.
    pub position: u32,
    pub severity: Severity,
    pub matcher: OpId,
    /// Runs of [`RuleProgram::required`]. A file must hold an atom of each run, or the document
    /// cannot match in it.
    pub required: Vec<Run>,
    pub fix: Option<TemplateFix>,
    pub rewriters: Vec<Rewriter>,
}

/// The documents to try on a node of `kind` whose anchor is `anchor`.
///
/// The anchor of a name is the name. The anchor of an attribute is its last name, that of a call
/// or a subscript is the last name of what is called or indexed, and that of a keyword argument is
/// the keyword. So the cost of a file does not grow with the number of rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnchorEntry {
    pub kind: KindId,
    pub anchor: AtomId,
    /// A run of [`RuleProgram::dispatch`].
    pub documents: Run,
}

/// Every table that an executor needs to run a set of rules.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuleProgram {
    pub packs: Vec<String>,
    pub documents: Vec<RuleDocument>,
    /// Every text that a rule compares with the text of a node.
    pub atoms: AtomTable,
    /// The atom of each kind that has no name, by the number of the kind.
    pub token_atoms: Vec<AtomId>,
    pub captures: Vec<String>,
    pub capture_sets: Vec<Vec<CaptureId>>,
    pub ops: Vec<MatcherOp>,
    /// Parallel to `ops`.
    pub infos: Vec<OpInfo>,
    pub operands: Vec<OpId>,
    pub kind_sets: Vec<KindSet>,
    pub checks: Vec<Check>,
    pub calls: Vec<OpId>,
    pub patterns: Vec<Pattern>,
    pub text_sets: Vec<TextSet>,
    pub prefixes: Vec<Vec<String>>,
    pub regexes: Vec<TextPattern>,
    pub required: Vec<AtomId>,
    pub dispatch: Vec<DocumentId>,
    /// The documents to try on every node of a kind, by the number of the kind.
    pub by_kind: Vec<Run>,
    pub by_anchor: Vec<AnchorEntry>,
    /// How many [`MemoId`]s there are.
    pub memo_count: u32,
}

impl RuleProgram {
    pub fn document(&self, id: DocumentId) -> &RuleDocument {
        &self.documents[id.index()]
    }

    /// The name of the pack that a document belongs to.
    pub fn pack_name(&self, document: &RuleDocument) -> &str {
        &self.packs[document.pack.index()]
    }

    pub fn capture_name(&self, id: CaptureId) -> &str {
        &self.captures[id.index()]
    }
}
