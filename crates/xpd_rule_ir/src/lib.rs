//! Plain data for compiled rules.
//!
//! This crate is layer 1. A compiler writes a [`RuleProgram`] and an executor reads it, and this
//! crate depends on neither. The bundled rules are compiled when xpd is built and kept in the
//! binary form of [`RuleProgram::to_bytes`]. The rules of a user's project are compiled when xpd
//! runs.

mod atoms;
mod classify;
mod codec;
mod fix;
mod kinds;
mod program;

pub use atoms::{AtomId, AtomTable};
pub use classify::{ClassificationReport, CompileTier, DocumentTier};
pub use fix::{
    Expansion, LetterCase, Rewriter, Separator, Template, TemplateFix, TemplatePart, TextChange,
    Transform, Variable, last_indent,
};
pub use kinds::{FieldId, KindId, KindSet};
pub use program::{
    AnchorEntry, CallId, CaptureId, CaptureSetId, Check, DocumentId, KindSetId, MatcherOp, MemoId,
    OpId, OpInfo, PackId, Pattern, PatternId, PatternNode, PrefixSetId, RegexId, RuleDocument,
    RuleProgram, Run, Stop, TextPattern, TextSet, TextSetId,
};
pub use xpd_wire::Applicability;
