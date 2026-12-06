//! Fold-ablation evidence tracking and checklist invalidation for `xpd feature-engineering`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Result, ensure};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::ChecklistEntry;
use super::durable_store::feature_journal;
use super::run_journal::{AnswerRecord, Answered, ChecklistVerdict};
use super::run_probes::{RunWorkspace, resolve_git_path};
use super::workflow_registry::WorkflowId;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct FeatureEvidence {
    context: Value,
    candidates: BTreeMap<String, Value>,
    facts: Value,
}

impl FeatureEvidence {
    pub(super) fn from_read(read: &Value) -> Result<Self> {
        let manifest = &read["manifest"];
        let candidates = manifest["features"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|feature| {
                let id = feature["id"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("feature review candidate has no ID"))?;
                Ok((id.to_owned(), feature.clone()))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        let mut context = manifest.clone();
        if let Some(fields) = context.as_object_mut() {
            fields.remove("features");
        }
        let facts = read["facts"].clone();
        ensure!(
            !facts.is_null()
                || !candidates
                    .values()
                    .any(|candidate| candidate["kind"] == "feature"),
            "recorded feature-engineering with implemented candidates requires an adapter and measured lift"
        );
        Ok(Self {
            context,
            candidates,
            facts,
        })
    }

    pub(super) fn compatible(&self, other: &Self) -> Result<()> {
        for field in ["development", "target", "prediction_cutoff", "baseline"] {
            ensure!(
                self.context[field] == other.context[field],
                "manifest {field} changed during feature review"
            );
        }
        let protocol = &self.facts["protocol"];
        let compared = &other.facts["protocol"];
        for field in [
            "development_fingerprint",
            "split_fingerprint",
            "mode",
            "baseline",
            "metric",
            "direction",
            "development_rows",
        ] {
            ensure!(
                protocol[field] == compared[field],
                "feature adapter protocol changed {field}"
            );
        }
        let identities = |facts: &Value| -> Vec<Value> {
            facts["folds"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|fold| {
                    json!([
                        fold["id"],
                        fold["train_count"],
                        fold["validation_count"],
                        fold["boundary"]
                    ])
                })
                .collect()
        };
        ensure!(
            identities(&self.facts) == identities(&other.facts),
            "feature adapter fold identities or boundaries changed"
        );
        Ok(())
    }

    pub(super) fn stale_items(
        &self,
        current: &Self,
        changed: &BTreeSet<String>,
    ) -> BTreeSet<String> {
        let questions = ["mechanism", "availability", "regimes", "lineage", "value"];
        let mut stale: BTreeSet<String> = self
            .candidates
            .keys()
            .chain(current.candidates.keys())
            .flat_map(|id| {
                let before = self.candidates.get(id);
                let after = current.candidates.get(id);
                let owner_changed = [before, after].into_iter().flatten().any(|candidate| {
                    candidate["owner"]
                        .as_str()
                        .is_some_and(|owner| changed.contains(owner))
                });
                let all = owner_changed || before != after || self.context != current.context;
                let value = fold_scores(&self.facts, id).ne(fold_scores(&current.facts, id));
                questions
                    .into_iter()
                    .filter(move |question| all || (*question == "value" && value))
                    .map(move |question| format!("{id}/{question}"))
            })
            .collect();
        if !self.context.is_null() || !current.context.is_null() {
            let owner_changed = [&self.context, &current.context].into_iter().any(|ctx| {
                let owner = ctx["pipeline"]["owner"]
                    .as_str()
                    .unwrap_or("feature-engineering.json");
                changed.contains(owner)
            });
            let context_changed = owner_changed || self.context != current.context;
            let features_changed = fold_field(&self.facts, "baseline_stability")
                .ne(fold_field(&current.facts, "baseline_stability"))
                || fold_field(&self.facts, "stability").ne(fold_field(&current.facts, "stability"));
            let target_changed = fold_field(&self.facts, "target_profile")
                .ne(fold_field(&current.facts, "target_profile"))
                || self.facts.get("target_drift") != current.facts.get("target_drift");
            let groups_changed = fold_field(&self.facts, "group_structure")
                .ne(fold_field(&current.facts, "group_structure"));
            let variants_changed =
                fold_field(&self.facts, "variants").ne(fold_field(&current.facts, "variants"));
            let baseline_changed = fold_field(&self.facts, "baseline_score")
                .ne(fold_field(&current.facts, "baseline_score"));
            if context_changed || self.facts["protocol"] != current.facts["protocol"] {
                stale.insert("pipeline/ablation-scorer".to_owned());
            }
            if context_changed || features_changed || variants_changed || baseline_changed {
                stale.insert("pipeline/feature-transforms".to_owned());
            }
            if context_changed
                || self.candidates != current.candidates
                || features_changed
                || stale.iter().any(|item| item.ends_with("/value"))
                || variants_changed
            {
                stale.insert("pipeline/feature-exclusions".to_owned());
            }
            if context_changed || target_changed || variants_changed || baseline_changed {
                stale.insert("pipeline/target-transforms".to_owned());
            }
            if context_changed || groups_changed || variants_changed {
                stale.insert("pipeline/grouping".to_owned());
            }
            if context_changed || target_changed || variants_changed {
                stale.insert("pipeline/weighting".to_owned());
            }
        } else if !changed.is_empty() {
            stale.insert("pipeline/ablation-scorer".to_owned());
            stale.insert("pipeline/feature-exclusions".to_owned());
        }
        stale
    }

    pub(super) fn validate_answer(&self, answer: &Answered) -> Result<()> {
        let (id, question) = answer
            .item
            .split_once('/')
            .ok_or_else(|| anyhow::anyhow!("invalid feature checklist ID {}", answer.item))?;
        let reason = answer.reason.trim();
        ensure!(
            !reason.is_empty(),
            "the answered item {} has no reason",
            answer.item
        );
        if id == "pipeline" {
            return self.validate_pipeline_answer(question, answer.verdict, reason, &answer.item);
        }
        let candidate = self
            .candidates
            .get(id)
            .ok_or_else(|| anyhow::anyhow!("the checklist has no candidate {id}"))?;
        let hypothesis = candidate["kind"] == "hypothesis";
        if answer.verdict == ChecklistVerdict::NotApplicable {
            ensure!(
                hypothesis && matches!(question, "lineage" | "value"),
                "na does not apply to {}",
                answer.item
            );
            return Ok(());
        }
        if question == "mechanism" {
            ensure!(
                answer.verdict == ChecklistVerdict::Pass && SOURCE_LOCATOR.is_match(reason),
                "{} needs pass and a library key with a page or a primary source locator",
                answer.item
            );
        }
        if question == "availability" {
            ensure!(
                answer.verdict == ChecklistVerdict::Pass,
                "{} needs an availability justification with pass",
                answer.item
            );
        }
        if question == "value" {
            ensure!(
                fold_scores(&self.facts, id).count() >= 2,
                "{} needs measured fold lift evidence",
                answer.item
            );
        }
        Ok(())
    }

    fn validate_pipeline_answer(
        &self,
        question: &str,
        verdict: ChecklistVerdict,
        reason: &str,
        item: &str,
    ) -> Result<()> {
        ensure!(
            matches!(question, "ablation-scorer" | "feature-exclusions")
                || (!self.context.is_null()
                    && matches!(
                        question,
                        "feature-transforms" | "target-transforms" | "grouping" | "weighting"
                    )),
            "the checklist has no pipeline item {item}"
        );
        ensure!(
            reason.len() >= 20,
            "{item} needs concrete measured evidence or model-family justification"
        );
        if verdict == ChecklistVerdict::NotApplicable {
            ensure!(
                matches!(question, "grouping" | "weighting")
                    || (question == "ablation-scorer"
                        && self.facts["protocol"]["metric"].is_null()),
                "na does not apply to {item}"
            );
            if question == "grouping" {
                ensure!(
                    !has_measured_groups(&self.facts),
                    "na does not apply to {item} when group_structure measured at least two groups"
                );
            }
            return Ok(());
        }
        if question == "target-transforms" && verdict == ChecklistVerdict::Pass {
            let any_negative = target_flag(&self.facts, "any_negative", "has_negative");
            let any_nonpositive = target_flag(&self.facts, "any_nonpositive", "has_nonpositive");
            let has_guard = DOMAIN_GUARD.is_match(reason);
            if any_negative && NEGATIVE_UNSAFE_TRANSFORM.is_match(reason) && !has_guard {
                anyhow::bail!(
                    "unsafe negative target transform: {item} cites log/log1p/Box-Cox on a target with negative values; cite a shift, Yeo-Johnson, Guerrero, or why it was rejected"
                );
            }
            if any_nonpositive && NONPOSITIVE_UNSAFE_TRANSFORM.is_match(reason) && !has_guard {
                anyhow::bail!(
                    "unsafe non-positive target transform: {item} cites Box-Cox/LocalBoxCox/log on a non-positive target; cite a shift, log1p, Yeo-Johnson, Guerrero, or why it was rejected"
                );
            }
        }
        Ok(())
    }
}

static NEGATIVE_UNSAFE_TRANSFORM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(log1p|box[- ]?cox|localboxcox|np\.log)\b").expect("valid negative regex")
});

static NONPOSITIVE_UNSAFE_TRANSFORM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(box[- ]?cox|localboxcox|np\.log)\b").expect("valid nonpositive regex")
});

static DOMAIN_GUARD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(shift|offset|yeo[- ]?johnson|guerrero|reject|block|avoid|cannot|not used|skip|drop|unusable|unsafe)\b")
        .expect("valid domain-guard regex")
});

fn has_measured_groups(facts: &Value) -> bool {
    facts["folds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|fold| fold.get("group_structure").and_then(Value::as_object))
        .flat_map(|groups| groups.values())
        .any(|stats| {
            stats["group_count"]
                .as_u64()
                .is_some_and(|count| count >= 2)
        })
}

fn target_flag(facts: &Value, drift_key: &str, fold_key: &str) -> bool {
    if facts["target_drift"][drift_key].as_bool() == Some(true) {
        return true;
    }
    facts["folds"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|fold| fold["target_profile"][fold_key].as_bool() == Some(true))
}

static SOURCE_LOCATOR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)(https?://\S+|\bdoi\s*:\s*\S+|\b[a-z]+\d{4}[a-z0-9_-]*\b.*(?:\bp{1,2}\.\s*\d|\bpages?\s+\d|§\s*\w|\bsection\s+\w))"
).expect("valid source-locator pattern")
});

fn fold_scores<'a>(facts: &'a Value, id: &'a str) -> impl Iterator<Item = (&'a Value, &'a Value)> {
    facts["folds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(move |fold| Some((fold.get("baseline_score")?, fold["ablation"].get(id)?)))
}

fn fold_field<'a>(facts: &'a Value, field: &'a str) -> impl Iterator<Item = Option<&'a Value>> {
    facts["folds"]
        .as_array()
        .into_iter()
        .flatten()
        .map(move |fold| fold.get(field))
}

pub(super) fn plan_invalidation(
    recorded: Option<&FeatureEvidence>,
    measured: Option<&FeatureEvidence>,
    answers: &[Answered],
) -> Result<BTreeSet<String>> {
    match (recorded, measured) {
        (Some(recorded), Some(measured)) => {
            recorded.compatible(measured)?;
            for answer in answers {
                measured.validate_answer(answer)?;
            }
            Ok(recorded.stale_items(measured, &BTreeSet::new()))
        }
        _ => Ok(BTreeSet::new()),
    }
}

pub(super) fn gate_invalidation(
    recorded: Option<&FeatureEvidence>,
    before: Option<&FeatureEvidence>,
    after: Option<&FeatureEvidence>,
    changed: &BTreeSet<String>,
) -> Result<BTreeSet<String>> {
    match (recorded, before, after) {
        (Some(recorded), Some(before), Some(after)) => {
            recorded.compatible(before)?;
            before.compatible(after)?;
            Ok(recorded
                .stale_items(after, changed)
                .union(&recorded.stale_items(before, &BTreeSet::new()))
                .cloned()
                .collect())
        }
        _ => Ok(BTreeSet::new()),
    }
}

pub(super) fn invalidate_answers(
    answers: &mut BTreeMap<String, AnswerRecord>,
    stale: &BTreeSet<String>,
) {
    answers.retain(|item, _| !stale.contains(item));
}

/// Recorded feature-engineering paths, adapter, and settled answers used to annotate ad-hoc scans.
pub(super) struct RecordedFeatureList {
    pub(super) paths: Vec<PathBuf>,
    pub(super) adapter: Option<String>,
    feature_evidence: Option<FeatureEvidence>,
    answered: BTreeMap<String, AnswerRecord>,
}

impl RecordedFeatureList {
    /// Opens the latest recorded `feature-engineering` run for the repository at `top`, if any.
    pub(super) fn open(top: &Path) -> Result<Option<Self>> {
        let workspace = RunWorkspace {
            top: top.to_path_buf(),
            journal: resolve_git_path(
                top,
                &format!("xpd-{}.json", WorkflowId::FeatureEngineering.as_str()),
            )?,
        };
        let journal = feature_journal(&workspace)?;
        Ok(journal.map(|journal| Self {
            paths: journal
                .paths
                .into_iter()
                .map(|path| top.join(path))
                .collect(),
            adapter: journal.adapter,
            feature_evidence: journal.domain_evidence.and_then(|evidence| match evidence {
                super::domain_evidence::DomainEvidence::Feature(feature) => Some(feature),
                _ => None,
            }),
            answered: journal.answered,
        }))
    }

    /// Annotates fresh checklist entries with still-valid answers from the recorded run.
    pub(super) fn annotate(
        &self,
        read: Option<&impl Serialize>,
        checklist: &mut [ChecklistEntry],
    ) -> Result<()> {
        let stale = if let Some(read) = read {
            let evidence = FeatureEvidence::from_read(&serde_json::to_value(read)?)?;
            plan_invalidation(self.feature_evidence.as_ref(), Some(&evidence), &[])?
        } else {
            BTreeSet::new()
        };
        for item in checklist
            .iter_mut()
            .filter(|item| !stale.contains(&item.id))
        {
            item.answer = self
                .answered
                .get(&item.id)
                .map(serde_json::to_value)
                .transpose()?;
        }
        Ok(())
    }
}
