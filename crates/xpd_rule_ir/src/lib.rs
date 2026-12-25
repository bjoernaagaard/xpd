//! Plain data for compiled rules.
//!
//! This crate is layer 1. A compiler writes a [`RuleProgram`] and an executor reads it, and this
//! crate depends on neither. All tables borrow or own their contents, so the bundled rules can
//! live in static memory while the rules of a user's project live on the heap.

mod classify;
mod program;

pub use classify::{ClassificationReport, CompileTier, DocumentTier};
pub use program::{
    Anchor, Capture, FieldId, KindId, MatcherOp, OpId, OpRange, PatternId, RegexId, RuleDocument,
    RuleMeta, RuleProgram, Stop, TextSetId,
};
