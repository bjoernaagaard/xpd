//! Workspace-level typed-hole fix planning, plan execution, module moves, and codemod drivers.

pub(crate) mod files;
pub(crate) mod move_module;
pub(crate) mod plan;
pub(crate) mod plan_apply;
pub(crate) mod plan_ops;
pub(crate) mod untangle_fixes;
pub(crate) mod workspace;
