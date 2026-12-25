//! Runs rules over a [`SyntaxView`](xpd_python::SyntaxView) in one pass.
//!
//! This crate is layer 6. [`Linter`] holds a [`RuleProgram`](xpd_rule_ir::RuleProgram) and visits
//! each node of a file once. The kind of the node and its anchor, such as the name of the called
//! function, lead to the few documents that can match there. [`Suppressions`] then applies the
//! `ast-grep-ignore` comments of the file.

mod env;
mod eval;
mod native;
mod scan;
mod suppress;

pub use native::{NativeMatch, NativeRule, Rule};
pub use scan::{Captured, Linter, Match, ScanStats, Scratch};
pub use suppress::{Suppression, Suppressions};
