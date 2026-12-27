//! Project discovery, workspace analysis, maps and audits.

pub mod audit;
pub mod codemod;
pub mod dependency_use;
pub mod discovery;
pub mod git_tree;
pub mod graph;
pub mod map;
pub mod notebook;
pub mod package_check;
pub mod recheck;
pub mod venv;
pub mod version;

#[cfg(test)]
mod tests;
