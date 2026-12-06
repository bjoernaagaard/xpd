//! Evidence tracking and anti-rubber-stamp validation for recorded `xpd charts` runs.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use anyhow::{Result, bail, ensure};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::presentation_inventory::{self, PresentationWorkflow};

use super::orchestration::AcceptedState;
use super::run_journal::{Answered, ChecklistVerdict};
use crate::workflow_id::WorkflowId;

/// Minimum character length for substantive presentation checklist reasons and finding exceptions.
pub(crate) const MIN_REASON_LEN: usize = 25;
/// Minimum character length when accepting a `wrong`-tier distortion finding without fixing it.
pub(crate) const MIN_WRONG_EXCEPTION_LEN: usize = 40;

/// Whether `reason` holds at least `min_len` characters and is no generic approval such as "ok".
pub(crate) fn is_substantive_reason(reason: &str, min_len: usize) -> bool {
    let reason = reason.trim();
    reason.len() >= min_len && !RUBBER_STAMP_RE.is_match(reason)
}

fn default_charts_workflow() -> PresentationWorkflow {
    PresentationWorkflow::Charts
}

static RUBBER_STAMP_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(ok|okay|fine|good|lgtm|pass|passes|passed|checked|verified|looks\s+good|all\s+good|no\s+issues?|n/?a|not\s+applicable|none|reviewed|done|acceptable)[\s.!]*$",
    )
    .expect("valid rubber-stamp regex")
});

/// Snapshot of surveyed figures, runtime facts, and active mechanical findings for presentation ledgers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct ChartEvidence {
    #[serde(default = "default_charts_workflow")]
    workflow: PresentationWorkflow,
    figures: BTreeMap<String, FigureRecord>,
    facts: Value,
    findings: BTreeMap<String, FindingRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct FigureRecord {
    file: String,
    kind: String,
    library: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct FindingRecord {
    kind: String,
    tier: String,
    file: String,
    questions: Vec<String>,
}

impl ChartEvidence {
    /// Builds presentation evidence from serialized `read` and `findings` values of a survey.
    pub(super) fn from_survey(
        workflow: WorkflowId,
        read: &Value,
        findings_json: &Value,
    ) -> Result<Self> {
        let inv = presentation_inventory::load()?;
        let workflow = PresentationWorkflow::from_workflow_id(workflow)
            .unwrap_or(PresentationWorkflow::Charts);
        let mut figures = BTreeMap::new();
        for fig in read["figures"].as_array().into_iter().flatten() {
            let Some(id) = fig["id"].as_str() else {
                continue;
            };
            figures.insert(
                id.to_owned(),
                FigureRecord {
                    file: fig["file"].as_str().unwrap_or_default().to_owned(),
                    kind: fig["kind"].as_str().unwrap_or_default().to_owned(),
                    library: fig["library"].as_str().unwrap_or_default().to_owned(),
                },
            );
        }
        let mut findings = BTreeMap::new();
        for entry in findings_json.as_array().into_iter().flatten() {
            let Some(id) = entry["id"].as_str() else {
                continue;
            };
            let kind = entry["kind"].as_str().unwrap_or_default().to_owned();
            let tier = entry["tier"].as_str().unwrap_or("bad").to_owned();
            let file = entry["places"]
                .as_array()
                .and_then(|places| places.first())
                .and_then(|place| place["path"].as_str())
                .unwrap_or_default()
                .to_owned();
            let questions = inv
                .findings
                .iter()
                .find(|meta| meta.id == kind)
                .map(|meta| meta.questions.clone())
                .unwrap_or_default();
            findings.insert(
                id.to_owned(),
                FindingRecord {
                    kind,
                    tier,
                    file,
                    questions,
                },
            );
        }
        Ok(Self {
            workflow,
            figures,
            facts: read["facts"].clone(),
            findings,
        })
    }

    /// Returns checklist item prefixes or IDs whose prior verdicts are invalidated by edits or fact changes.
    pub(super) fn stale_items(
        &self,
        current: &Self,
        changed: &BTreeSet<String>,
    ) -> BTreeSet<String> {
        let mut stale_owners = BTreeSet::new();
        if self.facts == current.facts {
            for id in self.figures.keys().chain(current.figures.keys()) {
                let before = self.figures.get(id);
                let after = current.figures.get(id);
                let owner_changed = [before, after]
                    .into_iter()
                    .flatten()
                    .any(|record| changed.contains(&record.file));
                if owner_changed || before != after {
                    stale_owners.insert(id.clone());
                }
            }
        } else {
            stale_owners.extend(self.figures.keys().cloned());
            stale_owners.extend(current.figures.keys().cloned());
        }
        let inv = presentation_inventory::catalog();
        let mut stale = BTreeSet::new();
        for owner in stale_owners {
            for question in inv.questions_for(self.workflow) {
                stale.insert(format!("{owner}/{}", question.id));
            }
        }
        stale
    }

    /// Validates one submitted checklist verdict against substantive-reason rules, core-question
    /// non-waivability, active mechanical findings, and measured runtime facts.
    pub(super) fn validate_answer(&self, answer: &Answered) -> Result<()> {
        let (owner, question) = answer
            .item
            .split_once('/')
            .ok_or_else(|| anyhow::anyhow!("invalid chart checklist ID {}", answer.item))?;
        ensure!(
            is_substantive_reason(&answer.reason, MIN_REASON_LEN),
            "chart checklist violation: {} needs concrete visual or measured evidence (at least {MIN_REASON_LEN} characters, not generic boilerplate)",
            answer.item
        );
        if answer.verdict == ChecklistVerdict::NotApplicable {
            let inv = presentation_inventory::load()?;
            ensure!(
                !inv.is_core_question(self.workflow, question),
                "{} checklist violation: na does not apply to core principle {}",
                self.workflow.as_str(),
                answer.item
            );
            return Ok(());
        }
        if answer.verdict == ChecklistVerdict::Pass {
            let owner_file = self.figures.get(owner).map(|rec| rec.file.as_str());
            for (finding_id, finding) in &self.findings {
                if !finding.questions.iter().any(|q| q == question) {
                    continue;
                }
                let matches_owner = owner_file.is_none_or(|file| {
                    finding.file.is_empty()
                        || finding.file == file
                        || !self.facts.is_null()
                            && finding.file == self.facts["adapter"].as_str().unwrap_or("")
                });
                if matches_owner {
                    bail!(
                        "chart checklist violation: {} cannot be answered with pass while mechanical finding {} (`{}`) is open; fix the finding or record an explicit exception",
                        answer.item,
                        finding_id,
                        finding.kind
                    );
                }
            }
            if question == "labels"
                && let Some(measured) = self.facts["figures"].as_array()
                && measured.iter().any(|fig| {
                    let text = &fig["facts"]["text"];
                    let title_empty = text["title"].as_str().unwrap_or("").trim().is_empty();
                    let axes_empty = text["axis_titles"].as_array().is_some_and(Vec::is_empty);
                    title_empty && axes_empty
                })
            {
                bail!(
                    "chart checklist violation: {} cannot be answered with pass when runtime facts show a figure with no title and no axis titles",
                    answer.item
                );
            }
        }
        Ok(())
    }

    /// Validates one accepted mechanical finding reason in a `charts` round plan.
    pub(super) fn validate_accepted(&self, item: &AcceptedState) -> Result<()> {
        let reason = item.reason.trim();
        ensure!(
            is_substantive_reason(reason, MIN_REASON_LEN),
            "chart finding exception {} needs a concrete domain justification (at least {MIN_REASON_LEN} characters, not generic boilerplate)",
            item.finding
        );
        if let Some(record) = self.findings.get(&item.finding)
            && record.tier == "wrong"
        {
            ensure!(
                reason.len() >= MIN_WRONG_EXCEPTION_LEN,
                "chart finding exception {} waives a `wrong`-tier distortion (`{}`); fix it or provide a detailed exception reason (at least {MIN_WRONG_EXCEPTION_LEN} characters)",
                item.finding,
                record.kind
            );
        }
        Ok(())
    }
}

pub(super) fn plan_invalidation(
    recorded: Option<&ChartEvidence>,
    measured: Option<&ChartEvidence>,
    answers: &[Answered],
    accepted: &[AcceptedState],
) -> Result<BTreeSet<String>> {
    match (recorded, measured) {
        (Some(recorded), Some(measured)) => {
            for answer in answers {
                measured.validate_answer(answer)?;
            }
            for item in accepted {
                measured.validate_accepted(item)?;
            }
            Ok(recorded.stale_items(measured, &BTreeSet::new()))
        }
        (None, Some(measured)) => {
            for answer in answers {
                measured.validate_answer(answer)?;
            }
            for item in accepted {
                measured.validate_accepted(item)?;
            }
            Ok(BTreeSet::new())
        }
        _ => Ok(BTreeSet::new()),
    }
}

pub(super) fn gate_invalidation(
    recorded: Option<&ChartEvidence>,
    before: Option<&ChartEvidence>,
    after: Option<&ChartEvidence>,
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
