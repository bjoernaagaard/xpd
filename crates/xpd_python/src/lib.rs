//! Python syntax and semantics for xpd.
//!
//! This crate is layer 3, and the only one that asks ty what code means. [`parse_python`],
//! [`parses_python`] and [`parses_python_cells`] need only text. [`authoring`] holds what code that
//! writes Python needs. [`notebook`] reads and edits Jupyter notebooks, and [`module_facts`] lists
//! what one file says about itself. [`Semantics`] answers questions about one file of a
//! [`ProjectDatabase`]. The feature `semantics` holds that half and all of ty, so that a build
//! script can compile rules without building ty for the host.

pub mod authoring;
#[cfg(feature = "semantics")]
mod database;
#[cfg(feature = "semantics")]
mod flow;
pub mod module_facts;
pub mod notebook;
pub mod query;
#[cfg(feature = "semantics")]
mod semantics;
mod syntax;
pub mod syntax_view;

#[cfg(feature = "semantics")]
pub use database::{Db, ProjectDatabase};
#[cfg(feature = "semantics")]
pub use flow::Source;
#[cfg(feature = "semantics")]
pub use semantics::{QualifiedName, Reaching, Resolution, Semantics};
pub use syntax::{parse_python, parses_python, parses_python_cells};
pub use syntax_view::{PyNode, SynField, SynKind, SyntaxNode, SyntaxView, field_id, kind_id};
#[cfg(feature = "semantics")]
pub use ty_python_core::definition::Definition;
