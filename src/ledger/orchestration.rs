//! The durable form of a ledger run, as a `duroxide` orchestration.
//!
//! [`ledger_run`] is the orchestration. It holds no file, clock or git access of
//! its own. Every measurement comes back as an activity result, every command
//! arrives on the `commands` queue, and the run that a caller sees is the JSON
//! mirror the orchestration writes with `set_custom_status` after each turn.
//! One receipt per command id lands in the instance key value store, outside
//! that mirror, so a caller can tell its own command apart from another
//! caller's turn. Replay rebuilds the same state from the same history, so the
//! collections here are ordered maps and sets only.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use duroxide::{OrchestrationContext, RetryPolicy};

use super::chart_evidence::{self, ChartEvidence};
use super::feature_evidence::{
    FeatureEvidence, gate_invalidation, invalidate_answers, plan_invalidation,
};
use super::gate_judge::{
    Compared, GateEvidence, Speedup, TimingVerdict, approval_reason, is_repository_file, judge_fix,
    judge_timing_verdict,
};
use super::model_evidence::{self, ModelEvidence};
pub(super) use super::run_journal::{AnswerRecord, Answered, BenchTiming, Goal, WorkloadSource};
use super::workflow_registry::{FeatureEvidencePolicy, WorkflowId};
use crate::optimize::pytest_capture::PytestCaptureSnapshot;
use crate::optimize::pytest_comparison::PytestFinishRecord;

/// The name the orchestration is registered and started under.
pub(crate) const ORCHESTRATION_NAME: &str = "LedgerRun";
/// The durable queue that every mutating command arrives on, in order.
pub(crate) const COMMAND_QUEUE: &str = "commands";
/// How many times a fix may fail its gate before the next stage is to drop it.
pub(crate) const MAX_GATE_ATTEMPTS: usize = 2;

/// The activity that measures the commit a run starts from.
pub(crate) const ACT_INIT_BASELINE: &str = "InitBaseline";
/// The activity that surveys the working tree a plan cites findings from.
pub(crate) const ACT_VALIDATE_PLAN: &str = "ValidatePlan";
/// The activity that measures one gated fix.
pub(crate) const ACT_GATE_FIX: &str = "GateFix";
/// The activity that surveys the tree a run finishes on.
pub(crate) const ACT_FINISH_RUN: &str = "FinishRun";

/// The key of the receipt of one command in the instance store.
pub(crate) fn receipt_key(command_id: &str) -> String {
    format!("receipt:{command_id}")
}

/// One check of the project, as the baseline measured it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CheckState {
    pub(crate) command: String,
    /// Whether it passed when the run started. A check that failed then gates nothing.
    pub(crate) passed: bool,
}

/// A benchmark workload tracked across the run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct BenchState {
    #[serde(default)]
    pub(crate) source: WorkloadSource,
    pub(crate) command: String,
    pub(crate) runs: usize,
    pub(crate) baseline: BenchTiming,
    pub(crate) current: BenchTiming,
    /// The class of machine that timed `baseline` and `current`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) host_fingerprint: Option<String>,
}

/// How a fix ended. The shape matches the journal a run prints.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
pub(crate) enum FixOutcome {
    Kept {
        commit: String,
        fixed: Vec<String>,
        added: Vec<String>,
        #[serde(default)]
        lines_before: usize,
        #[serde(default)]
        lines_after: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timing_before: Option<Box<BenchTiming>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timing_after: Option<Box<BenchTiming>>,
    },
    Dropped {
        reason: String,
    },
}

/// One fix of a plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FixState {
    pub(crate) id: String,
    pub(crate) title: String,
    #[serde(default)]
    pub(crate) findings: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) questions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) goal: Option<Goal>,
    #[serde(default)]
    pub(crate) changes_interface: bool,
    /// Files outside the paths of the run that the fix may change, from the top of the
    /// repository. A fix that names one waits for the user's yes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) outside: Vec<String>,
    #[serde(default)]
    pub(crate) approved: bool,
    #[serde(default)]
    pub(crate) attempts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) timing_verdicts: Vec<TimingVerdict>,
    #[serde(default, flatten, skip_serializing_if = "Option::is_none")]
    pub(crate) outcome: Option<FixOutcome>,
}

/// A finding that is right as it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AcceptedState {
    pub(crate) finding: String,
    pub(crate) reason: String,
}

/// The state of a run, rebuilt on replay and mirrored in `custom_status`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct JournalState {
    pub(crate) base: String,
    pub(crate) current: String,
    pub(crate) paths: Vec<String>,
    pub(crate) checks: Vec<CheckState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) bench: Option<BenchState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) adapter: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) review_all_modules: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) working_tree: bool,
    pub(crate) was: usize,
    #[serde(default)]
    pub(crate) was_lines: usize,
    #[serde(default)]
    pub(crate) current_lines: usize,
    pub(crate) rounds: Vec<Vec<FixState>>,
    pub(crate) accepted: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) answered: BTreeMap<String, AnswerRecord>,
    /// The findings that commits outside the run added, which a gate pinned to the commit of
    /// its fix saw between the commit the run stood at and the commit before the fix.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) outside_added: BTreeSet<String>,
    pub(crate) finished: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) feature_evidence: Option<FeatureEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) model_evidence: Option<ModelEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) chart_evidence: Option<ChartEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) pytest_baseline: Option<PytestCaptureSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) pytest_finish: Option<PytestFinishRecord>,
}

/// The stage that comes next, with what to do in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct NextState {
    pub(crate) stage: String,
    pub(crate) text: String,
}

/// What `status` reads: the run and its next stage, as one JSON value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Snapshot {
    pub(crate) run: JournalState,
    pub(crate) next: NextState,
}

impl JournalState {
    pub(crate) fn fixes(&self) -> impl Iterator<Item = &FixState> {
        self.rounds.iter().flatten()
    }

    /// The first fix that is neither kept nor dropped.
    pub(crate) fn open(&self) -> Option<&FixState> {
        self.fixes().find(|fix| fix.outcome.is_none())
    }

    fn fix_mut(&mut self, id: &str) -> Result<&mut FixState, String> {
        let fix = (self.rounds.iter_mut().flatten()).find(|fix| fix.id == id);
        let Some(fix) = fix else {
            return Err(format!("the plan has no fix named {id}"));
        };
        if fix.outcome.is_some() {
            return Err(format!("the fix {id} is already settled"));
        }
        Ok(fix)
    }

    /// The stage that comes next for `workflow`.
    pub(crate) fn next(&self, workflow: WorkflowId) -> NextState {
        let cli = workflow.cli_path();
        if self.finished {
            return NextState {
                stage: "finished".to_owned(),
                text: format!("The run is finished. `xpd {cli} start` starts another."),
            };
        }
        let Some(fix) = self.open() else {
            let pkg_note = if super::packages::recommended(workflow).is_empty() {
                ""
            } else {
                " Check `packages` (installed vs missing) before choosing an implementation, \
                 and ask the user before falling back to manual code when a missing recommended \
                 package fits the task."
            };
            return NextState {
                stage: "plan".to_owned(),
                text: format!(
                    "Read the ledger with `xpd {cli} --format json` and judge each \
                     finding against the code.{pkg_note} Write the plan as JSON and run \
                     `xpd {cli} plan <file>`. When no finding is worth a fix, run \
                     `xpd {cli} finish`."
                ),
            };
        };
        let id = &fix.id;
        if (fix.changes_interface || !fix.outside.is_empty()) && !fix.approved {
            return NextState {
                stage: "ask".to_owned(),
                text: format!(
                    "The fix {id}, \"{}\", {}. Ask the \
                     user. After a yes run `xpd {cli} approve {id}`, and after a no \
                     run `xpd {cli} drop {id} --reason \"the user said no\"`.",
                    fix.title,
                    approval_reason(&fix.outside)
                ),
            };
        }
        if fix.attempts.len() >= MAX_GATE_ATTEMPTS {
            let restore = if self.working_tree {
                format!("git checkout {} -- <files>", self.current)
            } else {
                format!("git reset --hard {}", self.current)
            };
            return NextState {
                stage: "drop".to_owned(),
                text: format!(
                    "The fix {id} failed its gate {} times. Restore the files with \
                     `{restore}` and run `xpd {cli} drop {id} \
                     --reason \"...\"`.",
                    fix.attempts.len()
                ),
            };
        }
        let gate = if self.working_tree {
            format!(
                "run `xpd {cli} gate {id} --working-tree` or `xpd {cli} gate {id} --staged` without committing"
            )
        } else {
            format!("commit it, and run `xpd {cli} gate {id}`")
        };
        NextState {
            stage: "fix".to_owned(),
            text: if fix.findings.is_empty() {
                format!("Make the fix {id}, \"{}\", {gate}.", fix.title)
            } else {
                format!(
                    "Make the fix {id}, \"{}\", which removes the findings {}. Keep the \
                     behavior the same, {gate}.",
                    fix.title,
                    fix.findings.join(", ")
                )
            },
        }
    }

    pub(crate) fn snapshot(&self, workflow: WorkflowId) -> Snapshot {
        Snapshot {
            run: self.clone(),
            next: self.next(workflow),
        }
    }

    fn snapshot_json(&self, workflow: WorkflowId) -> String {
        serde_json::to_string(&self.snapshot(workflow))
            .expect("a journal snapshot always serializes")
    }
}

/// What starts a run. The baseline comes from `InitBaseline`, unless
/// `initial_state` carries a migrated journal, which skips that activity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct RunStartInput {
    /// The command id the start itself is receipted under.
    pub(crate) command_id: String,
    /// The registered ledger workflow, serialized as its kebab-case CLI name.
    pub(crate) command: WorkflowId,
    pub(crate) paths: Vec<String>,
    pub(crate) checks: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) bench: Option<(String, usize)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) adapter: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) review_all_modules: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) working_tree: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) initial_state: Option<JournalState>,
}

/// What `InitBaseline` measures at the commit a run starts from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct BaselineOutput {
    pub(crate) base: String,
    pub(crate) paths: Vec<String>,
    pub(crate) checks: Vec<CheckState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) bench: Option<BenchState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) adapter: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) review_all_modules: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) working_tree: bool,
    pub(crate) was: usize,
    pub(crate) was_lines: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) feature_evidence: Option<FeatureEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) model_evidence: Option<ModelEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) chart_evidence: Option<ChartEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) pytest_baseline: Option<PytestCaptureSnapshot>,
}

/// What `ValidatePlan` returns: the finding ids and per-figure checklist items of the working tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ValidatePlanOutput {
    pub(crate) known: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) checklist: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) feature_evidence: Option<FeatureEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) model_evidence: Option<ModelEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) chart_evidence: Option<ChartEvidence>,
}

/// What `GateFix` measures for one fix. The judgment itself stays pure, in
/// [`judge`], so an activity error and a gate rejection never mix.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct GateOutput {
    pub(crate) commit: String,
    pub(crate) broken: Vec<String>,
    pub(crate) before: BTreeSet<String>,
    pub(crate) after: BTreeSet<String>,
    pub(crate) lines_before: usize,
    pub(crate) lines_after: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) timing: Option<(BenchTiming, BenchTiming)>,
    /// Whether `timing` times both commits back to back, on a class of machine other than
    /// the one that timed the run's benchmark. Such a pair judges the fix, and the run keeps
    /// its own timings, which are on another scale.
    #[serde(default)]
    pub(crate) paired: bool,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) changed_files: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) checklist_before: BTreeMap<String, String>,
    /// The findings that commits outside the run added, which a gate pinned to the commit of
    /// its fix saw between the commit the run stood at and the commit before the fix.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) outside_added: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) feature_before: Option<FeatureEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) feature_after: Option<FeatureEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) model_before: Option<ModelEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) model_after: Option<ModelEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) chart_before: Option<ChartEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) chart_after: Option<ChartEvidence>,
}

/// What `FinishRun` surveys at the end of a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FinishOutput {
    pub(crate) before: BTreeSet<String>,
    pub(crate) after: BTreeSet<String>,
    /// The ids in `after` that are advice, which `finish` never asks a reason for.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) advice_after: BTreeSet<String>,
    pub(crate) current_lines: usize,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) checklist_after: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) checklist_requires_na: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) feature_evidence: Option<FeatureEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) model_evidence: Option<ModelEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) chart_evidence: Option<ChartEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) pytest_finish: Option<PytestFinishRecord>,
}

/// One mutating command on the `commands` queue.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Command {
    Plan {
        fixes: Vec<FixState>,
        #[serde(default)]
        accepted: Vec<AcceptedState>,
        #[serde(default)]
        answered: Vec<Answered>,
    },
    Approve {
        fix: String,
    },
    Gate {
        fix: String,
        /// The commit the fix was made at. No host path travels with a command.
        head: String,
    },
    SnapshotGate {
        fix: String,
        head: String,
    },
    Drop {
        fix: String,
        reason: String,
        /// The commit the submitting checkout stands at.
        head: String,
    },
    Finish,
}

/// A command with the id its receipt is filed under.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct CommandEnvelope {
    pub(crate) command_id: String,
    pub(crate) command: Command,
}

/// Whether a command was applied or turned away, with the stage after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ReceiptOutcome {
    Applied,
    Rejected,
}

/// The receipt of one command, kept in the instance store, never in the mirror.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Receipt {
    pub(crate) command_id: String,
    pub(crate) outcome: ReceiptOutcome,
    pub(crate) stage: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) detail: Option<String>,
}

impl Receipt {
    fn applied(command_id: &str, stage: &str) -> Self {
        Self {
            command_id: command_id.to_owned(),
            outcome: ReceiptOutcome::Applied,
            stage: stage.to_owned(),
            detail: None,
        }
    }

    fn rejected(command_id: &str, stage: &str, detail: String) -> Self {
        Self {
            command_id: command_id.to_owned(),
            outcome: ReceiptOutcome::Rejected,
            stage: stage.to_owned(),
            detail: Some(bounded_detail(detail)),
        }
    }
}

/// The most bytes of a rejection reason that a receipt or a fix attempt keeps. The instance
/// store fails a run whose key-value entry passes 64 KiB, so a reason that lists thousands of
/// ids must be cut before it is stored.
const REJECTION_DETAIL_BYTES: usize = 8 * 1024;

/// How many ids a rejection reason names before it counts the rest.
const REJECTION_IDS_SHOWN: usize = 40;

/// `detail` cut to [`REJECTION_DETAIL_BYTES`] at a character boundary, with a note of what
/// was left out.
pub(crate) fn bounded_detail(detail: String) -> String {
    if detail.len() <= REJECTION_DETAIL_BYTES {
        return detail;
    }
    let mut cut = REJECTION_DETAIL_BYTES;
    while !detail.is_char_boundary(cut) {
        cut -= 1;
    }
    format!(
        "{} ... ({} more bytes left out of the stored reason)",
        &detail[..cut],
        detail.len() - cut
    )
}

/// The first [`REJECTION_IDS_SHOWN`] of `ids` joined by commas, then a count of the rest.
pub(crate) fn join_ids_capped(ids: &[&str]) -> String {
    if ids.len() <= REJECTION_IDS_SHOWN {
        return ids.join(", ");
    }
    format!(
        "{}, and {} more",
        ids[..REJECTION_IDS_SHOWN].join(", "),
        ids.len() - REJECTION_IDS_SHOWN
    )
}

/// The largest snapshot that `custom_status` mirrors whole. The instance store fails a run
/// whose custom status passes 256 KiB, so a larger snapshot is mirrored in pages.
const SNAPSHOT_INLINE_BYTES: usize = 128 * 1024;

/// The most bytes of one snapshot page, below the 64 KiB limit of a key-value entry.
const SNAPSHOT_PAGE_BYTES: usize = 60 * 1024;

/// What `custom_status` holds when the snapshot is mirrored in key-value pages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PagedSnapshotPointer {
    /// How many pages hold the snapshot, under the keys of [`snapshot_page_key`].
    pub(crate) snapshot_pages: usize,
    /// The SHA-256 of the whole snapshot text, as lowercase hex.
    pub(crate) sha256: String,
}

/// The key of page `page` of a paged snapshot.
pub(crate) fn snapshot_page_key(page: usize) -> String {
    format!("snapshot:{page}")
}

/// The SHA-256 of `text` as lowercase hex, which ties a pointer to its pages.
pub(crate) fn snapshot_digest(text: &str) -> String {
    super::fact_cache::sha256_hex(text.as_bytes())
}

/// `text` split into pages of at most [`SNAPSHOT_PAGE_BYTES`], each cut at a character
/// boundary.
fn snapshot_pages(text: &str) -> Vec<&str> {
    let mut pages = Vec::new();
    let mut rest = text;
    while rest.len() > SNAPSHOT_PAGE_BYTES {
        let mut cut = SNAPSHOT_PAGE_BYTES;
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        let (page, after) = rest.split_at(cut);
        pages.push(page);
        rest = after;
    }
    pages.push(rest);
    pages
}

/// Whether a fix is kept, with the exact rules of the journal gate.
fn judge(
    workflow: WorkflowId,
    paths: &[String],
    fix: &FixState,
    output: &GateOutput,
) -> Result<Compared, String> {
    judge_fix(&GateEvidence {
        workflow,
        paths,
        outside: &fix.outside,
        findings: &fix.findings,
        questions: &fix.questions,
        goal: fix.goal,
        before: &output.before,
        after: &output.after,
        broken: &output.broken,
        lines: (output.lines_before, output.lines_after),
        timing: output
            .timing
            .as_ref()
            .map(|(before, after)| (before, after)),
        changed_files: &output.changed_files,
        checklist_before: &output.checklist_before,
    })
}

/// Mirrors `text` for readers: whole in `custom_status` while it is small, and otherwise in
/// key-value pages with a pointer in `custom_status`. One turn commits the pointer and its pages
/// together, and the digest lets a reader tell a pointer from the pages of another turn.
pub(crate) fn publish_mirrored_text(ctx: &OrchestrationContext, text: String) {
    if text.len() <= SNAPSHOT_INLINE_BYTES {
        ctx.set_custom_status(text);
        return;
    }
    let pages = snapshot_pages(&text);
    for (page, part) in pages.iter().enumerate() {
        ctx.set_kv_value(snapshot_page_key(page), *part);
    }
    let pointer = PagedSnapshotPointer {
        snapshot_pages: pages.len(),
        sha256: snapshot_digest(&text),
    };
    ctx.set_custom_status(
        serde_json::to_string(&pointer).expect("a snapshot pointer always serializes"),
    );
}

fn publish(ctx: &OrchestrationContext, state: &JournalState, workflow: WorkflowId) {
    publish_mirrored_text(ctx, state.snapshot_json(workflow));
}

fn receipt(ctx: &OrchestrationContext, receipt: &Receipt) {
    ctx.set_kv_value_typed(receipt_key(&receipt.command_id), receipt);
}

/// Transient activity errors retry here. A gate that rejects a fix is an
/// `Ok` activity result, never an error, so it never reaches this policy.
fn transient() -> RetryPolicy {
    RetryPolicy::new(3)
}

fn validate_plan_entries(
    state: &JournalState,
    known: &ValidatePlanOutput,
    fixes: &[FixState],
    accepted: &[AcceptedState],
    answered: &[Answered],
) -> Result<(), String> {
    let mut named: BTreeSet<&str> = state.fixes().map(|fix| fix.id.as_str()).collect();
    for fix in fixes {
        if !named.insert(fix.id.as_str()) {
            return Err(format!("two fixes are named {}", fix.id));
        }
        if fix.findings.is_empty() && fix.questions.is_empty() && fix.goal.is_none() {
            return Err(format!(
                "the fix {} names no finding, names no checklist question and sets no goal",
                fix.id
            ));
        }
        for file in &fix.outside {
            if !is_repository_file(file) {
                return Err(format!(
                    "the fix {} names the outside file {file:?}, which is no path from the top of the repository",
                    fix.id
                ));
            }
        }
        if fix.goal == Some(Goal::Design) && fix.questions.is_empty() {
            return Err(format!(
                "the fix {} has a design goal, which must name at least one checklist question",
                fix.id
            ));
        }
        if matches!(fix.goal, Some(Goal::Faster | Goal::Both)) && state.bench.is_none() {
            return Err(format!(
                "the fix {} has a speed goal, which needs `--bench` or `--adapter` on `start`",
                fix.id
            ));
        }
        if fix.outcome.is_some() || !fix.attempts.is_empty() || fix.approved {
            return Err(format!(
                "the fix {} holds fields that only xpd writes",
                fix.id
            ));
        }
    }
    let cited = (fixes.iter().flat_map(|fix| &fix.findings))
        .chain(accepted.iter().map(|item| &item.finding));
    for id in cited {
        if !known.known.contains(id) {
            return Err(format!("the ledger of today has no finding {id}"));
        }
    }
    let cited_questions =
        (fixes.iter().flat_map(|fix| &fix.questions)).chain(answered.iter().map(|item| &item.item));
    for item in cited_questions {
        if !known.checklist.contains_key(item) {
            return Err(format!("the checklist of today has no item {item}"));
        }
    }
    for item in accepted {
        if item.reason.trim().is_empty() {
            return Err(format!(
                "the accepted finding {} has no reason",
                item.finding
            ));
        }
    }
    for item in answered {
        if item.reason.trim().is_empty() {
            return Err(format!("the answered item {} has no reason", item.item));
        }
    }
    Ok(())
}

async fn apply_plan(
    ctx: &OrchestrationContext,
    state: &mut JournalState,
    fixes: Vec<FixState>,
    accepted: Vec<AcceptedState>,
    answered: Vec<Answered>,
) -> Result<(), String> {
    if state.finished {
        return Err("the run is finished".to_owned());
    }
    if let Some(open) = state.open() {
        return Err(format!(
            "the fix {} is still open. Gate it or drop it before the next plan",
            open.id
        ));
    }
    let known: ValidatePlanOutput = ctx
        .schedule_activity_with_retry_typed(ACT_VALIDATE_PLAN, &state.paths, transient())
        .await
        .map_err(|error| format!("the plan survey failed: {error}"))?;
    let mut invalidated = plan_invalidation(
        state.feature_evidence.as_ref(),
        known.feature_evidence.as_ref(),
        &answered,
    )
    .map_err(|error| error.to_string())?;
    invalidated.extend(
        model_evidence::plan_invalidation(
            state.model_evidence.as_ref(),
            known.model_evidence.as_ref(),
            &answered,
        )
        .map_err(|error| error.to_string())?,
    );
    invalidated.extend(
        chart_evidence::plan_invalidation(
            state.chart_evidence.as_ref(),
            known.chart_evidence.as_ref(),
            &answered,
            &accepted,
        )
        .map_err(|error| error.to_string())?,
    );
    validate_plan_entries(state, &known, &fixes, &accepted, &answered)?;
    invalidate_answers(&mut state.answered, &invalidated);
    state.feature_evidence = known.feature_evidence;
    state.model_evidence = known.model_evidence;
    state.chart_evidence = known.chart_evidence;
    for item in accepted {
        state.accepted.insert(item.finding, item.reason);
    }
    for item in answered {
        let (id, record) = item.into_pair();
        state.answered.insert(id, record);
    }
    if !fixes.is_empty() {
        state.rounds.push(fixes);
    }
    Ok(())
}

async fn apply_gate(
    ctx: &OrchestrationContext,
    workflow: WorkflowId,
    state: &mut JournalState,
    id: &str,
    head: &str,
) -> Result<(), String> {
    let open = state.open().map(|fix| fix.id.clone());
    if open.as_deref() != Some(id) {
        return Err(format!(
            "the fix that is open is {}",
            open.as_deref().unwrap_or("none")
        ));
    }
    let asked = (state.open())
        .filter(|fix| (fix.changes_interface || !fix.outside.is_empty()) && !fix.approved)
        .map(|fix| approval_reason(&fix.outside));
    if let Some(reason) = asked {
        return Err(format!(
            "the fix {id} {reason}, and the user has not said yes"
        ));
    }
    if head == state.current {
        return Err(format!("no commit was made since {}", state.current));
    }
    let input = serde_json::json!({
        "fix": id,
        "current": state.current,
        "head": head,
        "paths": state.paths,
    });
    let output: GateOutput = ctx
        .schedule_activity_with_retry_typed(ACT_GATE_FIX, &input, transient())
        .await
        .map_err(|error| format!("the gate survey failed: {error}"))?;
    if output.commit != head {
        return Err(format!(
            "the gate measured {}, not the submitted {}",
            output.commit, head
        ));
    }
    let mut invalidated = gate_invalidation(
        state.feature_evidence.as_ref(),
        output.feature_before.as_ref(),
        output.feature_after.as_ref(),
        &output.changed_files,
    )
    .map_err(|error| error.to_string())?;
    invalidated.extend(model_evidence::gate_invalidation(
        state.model_evidence.as_ref(),
        output.model_before.as_ref(),
        output.model_after.as_ref(),
        &output.changed_files,
    ));
    invalidated.extend(chart_evidence::gate_invalidation(
        state.chart_evidence.as_ref(),
        output.chart_before.as_ref(),
        output.chart_after.as_ref(),
        &output.changed_files,
    ));
    let judged = {
        let paths = state.paths.clone();
        let fix = state.fix_mut(id)?;
        judge(workflow, &paths, fix, &output)
    };
    let questions = {
        let fix = state.fix_mut(id)?;
        fix.questions.clone()
    };
    record_gate_timing_verdict(workflow, state, id, &output);
    let fix = state.fix_mut(id)?;
    match judged {
        Ok(compared) => {
            fix.outcome = Some(FixOutcome::Kept {
                commit: output.commit.clone(),
                fixed: compared.fixed,
                added: compared.added,
                lines_before: output.lines_before,
                lines_after: output.lines_after,
                timing_before: output
                    .timing
                    .as_ref()
                    .map(|(before, _)| Box::new(before.clone())),
                timing_after: output
                    .timing
                    .as_ref()
                    .map(|(_, after)| Box::new(after.clone())),
            });
            apply_kept_gate_state(workflow, state, id, output, questions, &invalidated);
            Ok(())
        }
        Err(reason) => {
            let reason = bounded_detail(reason);
            fix.attempts.push(reason.clone());
            Err(reason)
        }
    }
}

fn record_gate_timing_verdict(
    workflow: WorkflowId,
    state: &mut JournalState,
    id: &str,
    output: &GateOutput,
) {
    let Some((before, after)) = output.timing.as_ref() else {
        return;
    };
    let Ok(fix) = state.fix_mut(id) else {
        return;
    };
    let wants_faster = fix
        .goal
        .is_some_and(|goal| matches!(goal, Goal::Faster | Goal::Both));
    let policy = workflow.spec().benchmark;
    let speedup = if wants_faster || policy.requires_speedup() {
        Speedup::Required
    } else {
        Speedup::Optional
    };
    fix.timing_verdicts
        .push(judge_timing_verdict(before, after, speedup, policy));
}

fn apply_kept_gate_state(
    workflow: WorkflowId,
    state: &mut JournalState,
    id: &str,
    output: GateOutput,
    questions: Vec<String>,
    invalidated: &BTreeSet<String>,
) {
    let commit = output.commit;
    state.current.clone_from(&commit);
    state.outside_added.extend(output.outside_added);
    state.current_lines = output.lines_after;
    if output.feature_after.is_some() {
        invalidate_answers(&mut state.answered, invalidated);
        state.feature_evidence = output.feature_after;
    }
    if output.model_after.is_some() {
        invalidate_answers(&mut state.answered, invalidated);
        state.model_evidence = output.model_after;
    }
    if output.chart_after.is_some() {
        invalidate_answers(&mut state.answered, invalidated);
        state.chart_evidence = output.chart_after;
    }
    for item in questions
        .into_iter()
        .filter(|_| workflow.spec().feature_evidence != FeatureEvidencePolicy::FoldAblation)
    {
        state.answered.insert(
            item,
            AnswerRecord::Fixed {
                fix: id.to_owned(),
                commit: commit.clone(),
            },
        );
    }
    if let (Some(bench), Some((_, after)), false) = (&mut state.bench, output.timing, output.paired)
    {
        bench.current = after;
    }
}

async fn apply_finish(ctx: &OrchestrationContext, state: &mut JournalState) -> Result<(), String> {
    if let Some(open) = state.open() {
        return Err(format!("the fix {} is still open", open.id));
    }
    let output: FinishOutput = ctx
        .schedule_activity_with_retry_typed(ACT_FINISH_RUN, &state.paths, transient())
        .await
        .map_err(|error| format!("the finish survey failed: {error}"))?;
    let unexplained: Vec<&str> = if output.chart_evidence.is_some() {
        output
            .after
            .iter()
            .filter(|id| !state.accepted.contains_key(*id))
            .map(String::as_str)
            .collect()
    } else {
        (output.after.difference(&output.before))
            .filter(|id| !output.advice_after.contains(*id))
            .filter(|id| !state.accepted.contains_key(*id))
            .filter(|id| !state.outside_added.contains(*id))
            .map(String::as_str)
            .collect()
    };
    if !unexplained.is_empty() {
        let label = if output.chart_evidence.is_some() {
            "these chart findings remain unresolved and have no accepted reason"
        } else {
            "these findings are new since the start and have no reason"
        };
        return Err(format!("{label}: {}", join_ids_capped(&unexplained)));
    }
    let mut invalidated = plan_invalidation(
        state.feature_evidence.as_ref(),
        output.feature_evidence.as_ref(),
        &[],
    )
    .map_err(|error| error.to_string())?;
    invalidated.extend(
        model_evidence::plan_invalidation(
            state.model_evidence.as_ref(),
            output.model_evidence.as_ref(),
            &[],
        )
        .map_err(|error| error.to_string())?,
    );
    invalidated.extend(
        chart_evidence::plan_invalidation(
            state.chart_evidence.as_ref(),
            output.chart_evidence.as_ref(),
            &[],
            &[],
        )
        .map_err(|error| error.to_string())?,
    );
    let unanswered: Vec<&str> = (output.checklist_after.iter())
        .filter(|item| {
            match state
                .answered
                .get(*item)
                .filter(|_| !invalidated.contains(*item))
            {
                None => true,
                Some(AnswerRecord::NotApplicable { .. }) => false,
                Some(_) => output.checklist_requires_na.contains(*item),
            }
        })
        .map(String::as_str)
        .collect();
    if !unanswered.is_empty() {
        return Err(format!(
            "these checklist items are unanswered: {}",
            join_ids_capped(&unanswered)
        ));
    }
    state.current_lines = output.current_lines;
    state.feature_evidence = output.feature_evidence;
    state.model_evidence = output.model_evidence;
    state.chart_evidence = output.chart_evidence;
    state.pytest_finish = output.pytest_finish;
    state.finished = true;
    Ok(())
}

fn journal_from_baseline(baseline: BaselineOutput) -> JournalState {
    JournalState {
        current: baseline.base.clone(),
        base: baseline.base,
        paths: baseline.paths,
        checks: baseline.checks,
        bench: baseline.bench,
        adapter: baseline.adapter,
        review_all_modules: baseline.review_all_modules,
        working_tree: baseline.working_tree,
        feature_evidence: baseline.feature_evidence,
        model_evidence: baseline.model_evidence,
        chart_evidence: baseline.chart_evidence,
        pytest_baseline: baseline.pytest_baseline,
        pytest_finish: None,
        was: baseline.was,
        was_lines: baseline.was_lines,
        current_lines: baseline.was_lines,
        rounds: Vec::new(),
        accepted: BTreeMap::new(),
        answered: BTreeMap::new(),
        outside_added: BTreeSet::new(),
        finished: false,
    }
}

/// The orchestration of one ledger run. It returns the final snapshot JSON,
/// which completes the instance, when a `finish` command ends the run.
pub(crate) async fn ledger_run(ctx: OrchestrationContext, input: String) -> Result<String, String> {
    let start: RunStartInput =
        serde_json::from_str(&input).map_err(|error| format!("bad run start: {error}"))?;
    let workflow = start.command;
    let mut state = if let Some(state) = start.initial_state {
        state
    } else {
        let baseline: BaselineOutput = ctx
            .schedule_activity_with_retry_typed(ACT_INIT_BASELINE, &start, transient())
            .await?;
        journal_from_baseline(baseline)
    };
    publish(&ctx, &state, workflow);
    receipt(
        &ctx,
        &Receipt::applied(&start.command_id, &state.next(workflow).stage),
    );
    if state.finished {
        return Ok(state.snapshot_json(workflow));
    }
    loop {
        let raw = ctx.dequeue_event(COMMAND_QUEUE).await;
        let envelope: CommandEnvelope = match serde_json::from_str(&raw) {
            Ok(envelope) => envelope,
            Err(error) => {
                ctx.trace_error(format!("a command was not understood: {error}"));
                continue;
            }
        };
        if ctx
            .get_kv_value(&receipt_key(&envelope.command_id))
            .is_some()
        {
            continue;
        }
        let applied = match envelope.command {
            Command::Plan {
                fixes,
                accepted,
                answered,
            } => apply_plan(&ctx, &mut state, fixes, accepted, answered).await,
            Command::Approve { fix } => state.fix_mut(&fix).map(|fix| {
                fix.approved = true;
            }),
            Command::Gate { fix, head } => {
                apply_gate(&ctx, workflow, &mut state, &fix, &head).await
            }
            Command::SnapshotGate { fix, head } => {
                let applied = apply_gate(&ctx, workflow, &mut state, &fix, &head).await;
                if applied.is_ok() {
                    state.working_tree = true;
                }
                applied
            }
            Command::Drop { fix, reason, head } => {
                if head == state.current {
                    state.fix_mut(&fix).map(|fix| {
                        fix.outcome = Some(FixOutcome::Dropped { reason });
                    })
                } else {
                    Err(format!(
                        "the commit is not {}, where the run stands",
                        state.current
                    ))
                }
            }
            Command::Finish => apply_finish(&ctx, &mut state).await,
        };
        let stage_after = state.next(workflow).stage;
        let receipt_value = match applied {
            Ok(()) => Receipt::applied(&envelope.command_id, &stage_after),
            Err(detail) => Receipt::rejected(&envelope.command_id, &stage_after, detail),
        };
        publish(&ctx, &state, workflow);
        receipt(&ctx, &receipt_value);
        if state.finished {
            return Ok(state.snapshot_json(workflow));
        }
    }
}
