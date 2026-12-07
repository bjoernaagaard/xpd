//! Compile-time registry of workflow tags referenced by rule pack manifests (`pack.yml`).
//!
//! This module imports only `core`/`std` so `build.rs` and `examples/xtask.rs` can include it
//! directly via `#[path = "src/workflow_id.rs"]` without adding workspace crates or
//! build dependencies.

use std::fmt;
use std::str::FromStr;

/// Error returned when a pack manifest or CLI workflow string does not match any [`WorkflowId`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UnknownWorkflowError(String);

impl fmt::Display for UnknownWorkflowError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "unknown workflow `{}`", self.0)
    }
}

impl std::error::Error for UnknownWorkflowError {}

/// Workflow domain tags used to associate rule packs with `xpo` / `xpv` workflows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum WorkflowId {
    Charts,
    DataPrep,
    Dspy,
    FeatureEngineering,
    MathOpt,
    Modeling,
    Tables,
    TimeSeries,
    Views,
}

impl WorkflowId {
    /// Every registered workflow tag in alphabetical order.
    pub(crate) const ALL: &'static [Self] = &[
        Self::Charts,
        Self::DataPrep,
        Self::Dspy,
        Self::FeatureEngineering,
        Self::MathOpt,
        Self::Modeling,
        Self::Tables,
        Self::TimeSeries,
        Self::Views,
    ];

    /// The exact kebab-case identifier for this workflow tag.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Charts => "charts",
            Self::DataPrep => "data-prep",
            Self::Dspy => "dspy",
            Self::FeatureEngineering => "feature-engineering",
            Self::MathOpt => "math-opt",
            Self::Modeling => "modeling",
            Self::Tables => "tables",
            Self::TimeSeries => "time-series",
            Self::Views => "views",
        }
    }
}

impl fmt::Display for WorkflowId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for WorkflowId {
    type Err = UnknownWorkflowError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .iter()
            .copied()
            .find(|id| id.as_str() == raw)
            .ok_or_else(|| UnknownWorkflowError(raw.to_owned()))
    }
}
