//! Runs rules over a [`SyntaxView`](xpd_python::SyntaxView) in one pass.
//!
//! This crate is layer 6. [`Linter`] holds a [`RuleProgram`](xpd_rule_ir::RuleProgram) and visits
//! each node of a file once. The kind of the node and its anchor, such as the name of the called
//! function, lead to the few documents that can match there. [`Suppressions`] then applies the
//! `ast-grep-ignore` comments of the file. A [`Session`] runs single documents on single nodes, and
//! makes their fixes.

mod env;
mod eval;
mod native;
mod scan;
mod session;
mod suppress;

pub use native::{NativeMatch, NativeRule, Rule};
pub use regex_automata::meta::Regex;
pub use scan::{Linter, Match, ScanStats, Scratch};
pub use session::Session;
pub use suppress::{Suppression, Suppressions};
