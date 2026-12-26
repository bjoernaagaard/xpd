//! Builders of edits.
//!
//! A builder reads [`PyNode`](xpd_python::PyNode)s and returns [`Edit`](ruff_diagnostics::Edit)s
//! that touch only what changes. A fixer collects the edits in a [`Draft`](crate::Draft).

mod call;
mod import;
mod parameter;
mod rename;
mod render;
mod statement;

pub use call::{CallEditor, call_around};
pub use import::ImportEditor;
pub use parameter::add_parameter;
pub use rename::Rename;
pub use render::Render;
pub use statement::StmtEditor;
