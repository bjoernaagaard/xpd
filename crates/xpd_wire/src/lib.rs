//! Contract types that every xpd surface shares: rule names, severities, fix safety and locations.
//!
//! This crate is layer 0. It holds data and its text forms, and no analysis.

mod applicability;
mod location;
mod rule_id;
mod severity;
mod workflow_id;

pub use applicability::Applicability;
pub use location::{Position, RelatedLocation};
pub use rule_id::RuleId;
pub use severity::Severity;
pub use workflow_id::{UnknownWorkflowError, WorkflowId};
