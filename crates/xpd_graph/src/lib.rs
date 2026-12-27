//! Cross-module analysis over resolved imports and symbol facts from language backends.

pub mod facts;
pub mod findings;
pub mod graph;
pub mod python;
pub mod zones;

pub use facts::*;
pub use findings::*;
pub use graph::*;
pub use python::{PythonBackend, from_python_facts, module_graph_facts_from_db};
pub use zones::*;

#[cfg(test)]
mod tests;
