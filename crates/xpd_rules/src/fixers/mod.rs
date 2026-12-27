//! Single-file structural fixers built on [`xpd_python::PyNode`] and [`xpd_fix`].

pub mod array;
pub(crate) mod common;
pub mod core;
pub mod ml;
pub mod native;
pub mod pandas;
pub mod plotly;
pub mod python;
pub mod stats;

pub use common::validate_edits;
