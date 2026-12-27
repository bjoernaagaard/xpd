//! Codemods that change several Python files together.
//!
//! [`python_workspace`] plans the fixes of the `python/*` rules that update callers in other files.
//! [`symbol_rename`] renames a top-level function or class with everything that imports it, and
//! [`single_file_rename`] renames a local name. [`untangle_fixes`] plans the fixes of the
//! `untangle/*` rules. A planner returns [`files::ByteEdit`]s or refuses,
//! and [`files`] checks and writes them.

pub mod files;
pub mod imports;
pub mod python_workspace;
pub mod single_file_rename;
pub mod symbol_rename;
pub mod untangle_fixes;

mod names;
mod scopes;
#[cfg(test)]
mod tests;
