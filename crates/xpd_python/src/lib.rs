//! Python syntax and semantics for xpd.
//!
//! This crate is layer 3, and the only one that asks ty what code means. [`parse_python`],
//! [`parses_python`] and [`parses_python_cells`] need only text. [`Semantics`] answers questions
//! about one file of a [`ProjectDatabase`].

mod database;
mod semantics;
mod syntax;

pub use database::ProjectDatabase;
pub use semantics::{QualifiedName, Reaching, Resolution, Semantics};
pub use syntax::{parse_python, parses_python, parses_python_cells};
pub use ty_python_core::definition::Definition;
