//! Model-training fact tracking and checklist invalidation for `xpd modeling`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use anyhow::{Result, ensure};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::run_journal::{Answered, ChecklistVerdict};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct ModelEvidence {
    models: BTreeMap<String, ModelRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ModelRecord {
    file: String,
    binding: String,
    facts: Value,
}

impl ModelEvidence {
    pub(super) fn from_read(read: &Value) -> Result<Self> {
        let mut facts_by_id: BTreeMap<String, Value> = BTreeMap::new();
        if let Some(entries) = read["facts"]["models"].as_array() {
            for entry in entries {
                if let Some(id) = entry["id"].as_str() {
                    facts_by_id.insert(id.to_owned(), entry.clone());
                }
            }
        }
        let mut models = BTreeMap::new();
        for model in read["models"].as_array().into_iter().flatten() {
            let id = model["id"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("model review entry has no ID"))?;
            let file = model["file"].as_str().unwrap_or_default().to_owned();
            let binding = model["binding"].as_str().unwrap_or_default().to_owned();
            let facts = facts_by_id.remove(id).unwrap_or(Value::Null);
            models.insert(
                id.to_owned(),
                ModelRecord {
                    file,
                    binding,
                    facts,
                },
            );
        }
        Ok(Self { models })
    }

    pub(super) fn stale_items(
        &self,
        current: &Self,
        changed: &BTreeSet<String>,
    ) -> BTreeSet<String> {
        let all_questions = [
            "model-family",
            "grouped-predictors",
            "validation-scheme",
            "cv-optimization",
            "baseline-comparison",
            "metric-and-loss",
            "feature-exclusions",
            "probability-calibration",
            "uncertainty-and-conformal",
            "first-failure",
            "model-explanation",
            "pipeline-evidence",
        ];
        let mut stale = BTreeSet::new();
        for id in self.models.keys().chain(current.models.keys()) {
            let before = self.models.get(id);
            let after = current.models.get(id);
            let owner_changed = [before, after]
                .into_iter()
                .flatten()
                .any(|record| changed.contains(&record.file));
            if owner_changed || before.is_none() || after.is_none() {
                for question in all_questions {
                    stale.insert(format!("{id}/{question}"));
                }
                continue;
            }
            let (Some(before), Some(after)) = (before, after) else {
                continue;
            };
            if before.facts == after.facts {
                continue;
            }
            let b = &before.facts;
            let a = &after.facts;
            if b.get("estimator_profile") != a.get("estimator_profile")
                || b.get("candidate_summary") != a.get("candidate_summary")
            {
                for q in ["model-family", "baseline-comparison", "first-failure"] {
                    stale.insert(format!("{id}/{q}"));
                }
            }
            if b.get("folds") != a.get("folds")
                || b.get("splitter") != a.get("splitter")
                || b.get("scorer") != a.get("scorer")
                || b.get("baseline") != a.get("baseline")
            {
                for q in [
                    "validation-scheme",
                    "cv-optimization",
                    "baseline-comparison",
                    "metric-and-loss",
                    "feature-exclusions",
                    "grouped-predictors",
                    "first-failure",
                ] {
                    stale.insert(format!("{id}/{q}"));
                }
            }
            if b.get("probability_calibration") != a.get("probability_calibration") {
                stale.insert(format!("{id}/probability-calibration"));
            }
            if b.get("interval_coverage") != a.get("interval_coverage") {
                stale.insert(format!("{id}/uncertainty-and-conformal"));
            }
        }
        stale
    }

    pub(super) fn validate_answer(&self, answer: &Answered) -> Result<()> {
        let (id, question) = answer
            .item
            .split_once('/')
            .ok_or_else(|| anyhow::anyhow!("invalid model checklist ID {}", answer.item))?;
        let reason = answer.reason.trim();
        ensure!(
            reason.len() >= 20,
            "{} needs concrete measured evidence or justification (at least 20 characters)",
            answer.item
        );
        let Some(record) = self.models.get(id) else {
            anyhow::bail!("the checklist has no model {id}");
        };
        let facts = &record.facts;
        if answer.verdict == ChecklistVerdict::NotApplicable {
            ensure!(
                matches!(
                    question,
                    "grouped-predictors"
                        | "cv-optimization"
                        | "probability-calibration"
                        | "uncertainty-and-conformal"
                        | "model-explanation"
                        | "pipeline-evidence"
                ),
                "na does not apply to {}",
                answer.item
            );
            if question == "grouped-predictors" {
                ensure!(
                    !has_measured_groups(facts),
                    "na does not apply to {} when group_performance measured at least two groups",
                    answer.item
                );
            }
            if question == "probability-calibration" {
                ensure!(
                    facts["probability_calibration"]["status"].as_str() != Some("measured"),
                    "na does not apply to {} when probability_calibration was measured",
                    answer.item
                );
            }
            if question == "uncertainty-and-conformal" {
                ensure!(
                    facts["interval_coverage"]["status"].as_str() != Some("measured"),
                    "na does not apply to {} when conformal interval_coverage was measured",
                    answer.item
                );
                ensure!(
                    POINT_ONLY_GUARD.is_match(reason),
                    "{} cannot be waived with na without explaining why point predictions alone suffice for the downstream decision",
                    answer.item
                );
            }
            return Ok(());
        }
        if question == "model-family" && answer.verdict == ChecklistVerdict::Pass {
            let profile = &facts["estimator_profile"];
            let scale_sensitive = profile["scale_sensitive"].as_bool() == Some(true);
            let has_scaler = profile["has_scaler_in_pipeline"].as_bool() == Some(true);
            let high_ratio = profile["feature_iqr_ratio"]
                .as_f64()
                .is_some_and(|ratio| ratio > 10.0);
            if scale_sensitive && !has_scaler && high_ratio && !SCALE_GUARD.is_match(reason) {
                anyhow::bail!(
                    "unscaled model checklist violation: {} reports a scale-sensitive model without a pipeline scaler on features with IQR ratio > 10; scale inputs in the Pipeline or explain why raw units are intentional",
                    answer.item
                );
            }
        }
        Ok(())
    }
}

static POINT_ONLY_GUARD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(point|deterministic|ranking|ordering|no uncertainty|no interval|not needed|downstream|unverified|no deployment|mapie)\b",
    )
    .expect("valid point-only regex")
});

static SCALE_GUARD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(scale|scaler|standard|robust|normaliz|already|unit|same scale|pipeline|transform|intentional)\b",
    )
    .expect("valid scale-guard regex")
});

fn has_measured_groups(facts: &Value) -> bool {
    facts["folds"].as_array().into_iter().flatten().any(|fold| {
        fold["group_performance"]["status"].as_str() == Some("measured")
            && fold["group_performance"]["group_count"]
                .as_u64()
                .is_some_and(|count| count >= 2)
    })
}

pub(super) fn plan_invalidation(
    recorded: Option<&ModelEvidence>,
    measured: Option<&ModelEvidence>,
    answers: &[Answered],
) -> Result<BTreeSet<String>> {
    match (recorded, measured) {
        (Some(recorded), Some(measured)) => {
            for answer in answers {
                measured.validate_answer(answer)?;
            }
            Ok(recorded.stale_items(measured, &BTreeSet::new()))
        }
        (None, Some(measured)) => {
            for answer in answers {
                measured.validate_answer(answer)?;
            }
            Ok(BTreeSet::new())
        }
        _ => Ok(BTreeSet::new()),
    }
}

pub(super) fn gate_invalidation(
    recorded: Option<&ModelEvidence>,
    before: Option<&ModelEvidence>,
    after: Option<&ModelEvidence>,
    changed: &BTreeSet<String>,
) -> BTreeSet<String> {
    match (recorded, before, after) {
        (Some(recorded), Some(before), Some(after)) => recorded
            .stale_items(after, changed)
            .union(&recorded.stale_items(before, &BTreeSet::new()))
            .cloned()
            .collect(),
        _ => BTreeSet::new(),
    }
}
