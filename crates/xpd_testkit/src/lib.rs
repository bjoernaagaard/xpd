//! Differential tests for the compiled rule engine.
//!
//! This crate is layer 12 and only tests use it. It is the one place besides `xpd` that may depend
//! on ast-grep and tree-sitter, because it compares the engine with them. The tree oracle compares
//! [`SyntaxView`](xpd_python::SyntaxView) with the grammar, and the match oracle compares the
//! matches of the bundled documents.
//!
//! Set `XPD_ORACLE_CORPUS` to a folder to also run the oracles on its Python files.

pub mod corpus;
pub mod matches;
pub mod tree;
