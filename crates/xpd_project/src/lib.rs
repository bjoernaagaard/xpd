//! Project discovery, workspace analysis, maps and audits.

pub mod audit;
pub mod codemod;
pub mod dependency_use;
pub mod discovery;
pub mod git_tree;
pub mod graph;
pub mod map;
mod native_symbols;
pub mod notebook;
pub mod package_check;
pub mod python_modules;
pub mod recheck;
pub mod redundancy;
pub mod venv;
pub mod version;
pub mod workspace_analysis;

#[cfg(test)]
mod tests;
