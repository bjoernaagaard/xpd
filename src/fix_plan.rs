//! Workspace-level typed-hole fix planning, plan execution, module moves, and codemod drivers.

pub(crate) mod move_module;
pub(crate) mod plan;
pub(crate) mod plan_apply;
pub(crate) mod plan_ops;
pub(crate) mod workspace;

#[cfg(test)]
#[path = "../tests/unit/plans_regressions.rs"]
mod tests;
