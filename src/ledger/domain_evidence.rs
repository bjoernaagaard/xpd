//! Unified workflow-specific evidence enum carried through recorded ledger journals and stages.

use std::collections::BTreeSet;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use super::chart_evidence::{self, ChartEvidence};
use super::feature_evidence::{self, FeatureEvidence};
use super::model_evidence::{self, ModelEvidence};
use super::orchestration::{AcceptedState, Answered};
use super::workflow_registry::WorkflowId;

/// Workflow-specific evidence snapshot attached to one recorded ledger state or survey.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum DomainEvidence {
    Feature(FeatureEvidence),
    Model(ModelEvidence),
    Chart(ChartEvidence),
}

impl DomainEvidence {
    /// Whether this snapshot carries feature-engineering fold-ablation evidence.
    pub(super) fn is_feature(&self) -> bool {
        matches!(self, Self::Feature(_))
    }

    /// Whether this snapshot carries presentation (`charts`, `tables`, `views`) evidence.
    pub(super) fn is_chart(&self) -> bool {
        matches!(self, Self::Chart(_))
    }

    /// Borrows the inner [`FeatureEvidence`] when this snapshot belongs to `feature-engineering`.
    pub(super) fn as_feature(&self) -> Option<&FeatureEvidence> {
        match self {
            Self::Feature(evidence) => Some(evidence),
            Self::Model(_) | Self::Chart(_) => None,
        }
    }

    /// Borrows the inner [`ModelEvidence`] when this snapshot belongs to `modeling`.
    pub(super) fn as_model(&self) -> Option<&ModelEvidence> {
        match self {
            Self::Model(evidence) => Some(evidence),
            Self::Feature(_) | Self::Chart(_) => None,
        }
    }

    /// Borrows the inner [`ChartEvidence`] when this snapshot belongs to a presentation workflow.
    pub(super) fn as_chart(&self) -> Option<&ChartEvidence> {
        match self {
            Self::Chart(evidence) => Some(evidence),
            Self::Feature(_) | Self::Model(_) => None,
        }
    }

    /// Computes checklist items invalidated between `previous` and `current` at `plan` or `finish`.
    pub(super) fn plan_invalidation(
        previous: Option<&Self>,
        current: Option<&Self>,
        answered: &[Answered],
        accepted: &[AcceptedState],
    ) -> Result<BTreeSet<String>> {
        let mut invalidated = feature_evidence::plan_invalidation(
            previous.and_then(Self::as_feature),
            current.and_then(Self::as_feature),
            answered,
        )?;
        invalidated.extend(model_evidence::plan_invalidation(
            previous.and_then(Self::as_model),
            current.and_then(Self::as_model),
            answered,
        )?);
        invalidated.extend(chart_evidence::plan_invalidation(
            previous.and_then(Self::as_chart),
            current.and_then(Self::as_chart),
            answered,
            accepted,
        )?);
        Ok(invalidated)
    }

    /// Computes checklist items invalidated across one gated fix transition.
    pub(super) fn gate_invalidation(
        previous: Option<&Self>,
        before: Option<&Self>,
        after: Option<&Self>,
        changed_files: &BTreeSet<String>,
    ) -> Result<BTreeSet<String>> {
        let mut invalidated = feature_evidence::gate_invalidation(
            previous.and_then(Self::as_feature),
            before.and_then(Self::as_feature),
            after.and_then(Self::as_feature),
            changed_files,
        )?;
        invalidated.extend(model_evidence::gate_invalidation(
            previous.and_then(Self::as_model),
            before.and_then(Self::as_model),
            after.and_then(Self::as_model),
            changed_files,
        ));
        invalidated.extend(chart_evidence::gate_invalidation(
            previous.and_then(Self::as_chart),
            before.and_then(Self::as_chart),
            after.and_then(Self::as_chart),
            changed_files,
        ));
        Ok(invalidated)
    }

    /// Human-readable noun describing findings for presentation workflows when `finish` blocks.
    pub(super) fn unresolved_presentation_noun(workflow: WorkflowId) -> &'static str {
        match workflow {
            WorkflowId::Charts => "chart",
            WorkflowId::Tables => "table",
            WorkflowId::Views => "view",
            _ => "presentation",
        }
    }
}
