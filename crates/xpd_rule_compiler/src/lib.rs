//! Compiles rule files to a [`RuleProgram`](xpd_rule_ir::RuleProgram).
//!
//! This crate is layer 5. The rule files keep the YAML of ast-grep, and each document means what
//! it means there. The bundled rules pass through this compiler when xpd is built, and the rules
//! of a user's project when xpd runs. A document that uses something the compiler does not know
//! gets the tier [`CompileTier::Interpreted`](xpd_rule_ir::CompileTier::Interpreted) and stays
//! with ast-grep.

mod compiler;
mod dispatch;
mod fix;
mod lower;
mod pattern;
mod share;
mod text;
mod yaml;

pub use compiler::{Compiled, Compiler, RuleSource, Utilities};
pub use yaml::{YamlError, parse_documents};
