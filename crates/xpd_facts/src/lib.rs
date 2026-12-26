//! What the values of a Python file are, and what the file does with them.
//!
//! This crate is layer 4. A [`DomainFact`] says that a value is a table, an array, an estimator or
//! a figure, or that it is certainly something else. [`definition_fact`] finds it for one
//! definition of a name, from the definitions that ty's use-def map says can reach each read, and
//! from what `xpd_models` says that library calls return. Loops, functions and other files of the
//! project need no depth limit, because Salsa repeats a cycle of queries until it settles.
//!
//! A lint rule asks through [`FileFacts`], which takes byte ranges. It asks ty for a type only
//! when the flow of the file does not say what a value is.

mod array;
pub mod calls;
mod code;
mod eval;
mod file;
mod guards;
mod lattice;
mod members;
mod objects;
mod queries;
mod table;
mod uses;

pub use eval::{is_builtin, is_modelled};
pub use file::{ArrayReq, FactsHost, FileFacts, Origin, RequiredDtype, Role, Step};
pub use lattice::{
    ArrayFact, Columns, DomainFact, EstimatorFact, Grouping, Key, Names, Strength, TableFact, Truth,
};
pub use queries::{
    ClassEvidence, ClassKind, EffectSummary, Evidence, Export, Exported, Reach, class_kind,
    definition_fact, exported_fact, function_effects, return_fact,
};
pub use uses::{Effect, Mutations, Use, mutations};
