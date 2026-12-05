//! Pure gate judgment rules and gate/finish measurement aggregation for recorded ledger runs.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use super::ChecklistOwners;
use super::chart_evidence::{self, ChartEvidence};
use super::feature_evidence::{FeatureEvidence, plan_invalidation};
use super::model_evidence::{self, ModelEvidence};
use super::run_journal::{AnswerRecord, BenchTiming, Goal, RunJournal, Timing, format_speedup};
use super::run_probes::{
    GateMode, RunWorkspace, SurveyProbe, broken_checks_in, commit_tree_oid, count_lines,
    count_lines_at_commit, diff_changed_files, measure_workload_in, snapshot_staged,
    snapshot_working_tree,
};
use super::workflow_registry::{BenchmarkPolicy, FeatureEvidencePolicy, WorkflowId};

/// Maximum allowed slowdown factor on `--bench` before a gate rejects a fix as a regression.
const MAX_SLOWDOWN: f64 = 1.15;
/// Minimum speedup factor required for a fix whose goal is `faster` or `both`, or any `--bench`
/// fix in a workflow with `BenchmarkPolicy::RequireSpeedup`.
const MIN_SPEEDUP: f64 = 0.98;

/// Structured timing judgment preserving ranges, spread, measured samples, and exact verdict.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimingVerdict {
    pub kept: bool,
    pub verdict: String,
    pub workload: String,
    pub unit: String,
    pub before_range_ms: [f64; 2],
    pub after_range_ms: [f64; 2],
    pub before_spread_ms: f64,
    pub after_spread_ms: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_samples_ms: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_samples_ms: Option<Vec<f64>>,
    pub reason: String,
}

fn round_spread(min_ms: f64, max_ms: f64) -> f64 {
    ((max_ms - min_ms) * 100.0).round() / 100.0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VerdictState {
    Kept,
    Rejected,
}

fn build_verdict(
    state: VerdictState,
    verdict: &str,
    workload: &str,
    before: &Timing,
    after: &Timing,
    reason: String,
) -> TimingVerdict {
    TimingVerdict {
        kept: state == VerdictState::Kept,
        verdict: verdict.to_owned(),
        workload: workload.to_owned(),
        unit: after
            .unit
            .clone()
            .or_else(|| before.unit.clone())
            .unwrap_or_else(|| "ms".to_owned()),
        before_range_ms: [before.min_ms, before.max_ms],
        after_range_ms: [after.min_ms, after.max_ms],
        before_spread_ms: round_spread(before.min_ms, before.max_ms),
        after_spread_ms: round_spread(after.min_ms, after.max_ms),
        before_samples_ms: before.samples_ms.clone(),
        after_samples_ms: after.samples_ms.clone(),
        reason,
    }
}

/// Evaluates `before` vs `after` with the exact gate rules and returns a structured [`TimingVerdict`].
pub(crate) fn judge_timing_verdict(
    before: &BenchTiming,
    after: &BenchTiming,
    speedup: Speedup,
    policy: BenchmarkPolicy,
) -> TimingVerdict {
    if before.workloads.is_empty() || after.workloads.is_empty() {
        return judge_total_verdict(&before.total, &after.total, speedup, policy);
    }
    judge_workloads_verdict(before, after, speedup, policy)
}

fn judge_total_verdict(
    before: &Timing,
    after: &Timing,
    speedup: Speedup,
    policy: BenchmarkPolicy,
) -> TimingVerdict {
    if speedup == Speedup::Required
        && let Err((verdict, reason)) = check_speedup_classified(before, after)
    {
        return build_verdict(
            VerdictState::Rejected,
            verdict,
            "total",
            before,
            after,
            reason,
        );
    }
    if let Err(reason) = check_slowdown(before, after, Slowdown::of_total(policy)) {
        return build_verdict(
            VerdictState::Rejected,
            "regressed",
            "total",
            before,
            after,
            reason,
        );
    }
    build_verdict(
        VerdictState::Kept,
        "kept",
        "total",
        before,
        after,
        format!(
            "Benchmark improved from {:.2} ms to {:.2} ms with disjoint intervals.",
            before.median_ms, after.median_ms
        ),
    )
}

fn judge_workloads_verdict(
    before: &BenchTiming,
    after: &BenchTiming,
    speedup: Speedup,
    policy: BenchmarkPolicy,
) -> TimingVerdict {
    if before.workloads.keys().ne(after.workloads.keys()) {
        let names = |timing: &BenchTiming| {
            (timing.workloads.keys().cloned())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let reason = format!(
            "The adapter's workloads changed from {} to {}, so the gate cannot compare them.",
            names(before),
            names(after)
        );
        return build_verdict(
            VerdictState::Rejected,
            "workload_mismatch",
            "total",
            &before.total,
            &after.total,
            reason,
        );
    }
    let pairs = || {
        (before.workloads.iter())
            .filter_map(|(name, b)| Some((name, b, after.workloads.get(name)?)))
    };
    for (name, b, a) in pairs() {
        if let Err(reason) = check_slowdown(b, a, Slowdown::of_workload(policy)) {
            return build_verdict(
                VerdictState::Rejected,
                "regressed",
                name,
                b,
                a,
                format!("Workload {name}: {reason}"),
            );
        }
    }
    if speedup == Speedup::Required
        && !pairs().any(|(_, b, a)| check_speedup_classified(b, a).is_ok())
    {
        let mut chosen_verdict = "insufficient_speedup";
        let mut chosen_pair: Option<(&str, &Timing, &Timing)> = None;
        let mut reasons = Vec::new();
        for (name, b, a) in pairs() {
            if let Err((kind, err)) = check_speedup_classified(b, a) {
                if chosen_pair.is_none() || kind == "inconclusive_overlap" {
                    chosen_verdict = kind;
                    chosen_pair = Some((name.as_str(), b, a));
                }
                reasons.push(format!("{name}: {err}"));
            }
        }
        let (workload, b, a) = chosen_pair.unwrap_or(("total", &before.total, &after.total));
        return build_verdict(
            VerdictState::Rejected,
            chosen_verdict,
            workload,
            b,
            a,
            format!(
                "No workload proved a speedup of at least 2% with timings that do not overlap. {}",
                reasons.join(" ")
            ),
        );
    }
    build_verdict(
        VerdictState::Kept,
        "kept",
        "total",
        &before.total,
        &after.total,
        format!(
            "Workloads passed timing gate ({:.2} ms -> {:.2} ms).",
            before.total.median_ms, after.total.median_ms
        ),
    )
}

/// Evaluates a JSON payload `{before, after, require_speedup?}` through [`judge_timing_verdict`].
///
/// # Errors
///
/// Returns an error when `input` is not valid JSON matching the `{before, after}` timing shape.
pub fn judge_timing_json(input: &str) -> Result<TimingVerdict> {
    #[derive(Deserialize)]
    struct PairInput {
        before: BenchTiming,
        after: BenchTiming,
        #[serde(default = "default_true")]
        require_speedup: bool,
    }
    fn default_true() -> bool {
        true
    }
    let parsed: PairInput =
        serde_json::from_str(input).context("invalid JSON for judge-timing differential input")?;
    let (speedup, policy) = if parsed.require_speedup {
        (Speedup::Required, BenchmarkPolicy::RequireSpeedup)
    } else {
        (Speedup::Optional, BenchmarkPolicy::NonOverlappingSlowdown)
    };
    Ok(judge_timing_verdict(
        &parsed.before,
        &parsed.after,
        speedup,
        policy,
    ))
}

/// Judges the timing of a fix. With a workload for each name, every workload is judged on its
/// own: none may regress, and when a speedup is needed at least one workload must prove it.
/// Without workloads, such as for `--bench` or a journal written before workloads were
/// recorded, the total is judged.
fn judge_timing(
    before: &BenchTiming,
    after: &BenchTiming,
    speedup: Speedup,
    policy: BenchmarkPolicy,
) -> Result<(), String> {
    let verdict = judge_timing_verdict(before, after, speedup, policy);
    if verdict.kept {
        Ok(())
    } else {
        Err(verdict.reason)
    }
}

/// Whether a gate needs a fix to prove a speedup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Speedup {
    Required,
    Optional,
}

/// What a slowdown of more than 15% in the median must also show before a gate rejects it.
#[derive(Debug, Clone, Copy)]
struct Slowdown {
    /// The least slowdown in milliseconds that counts.
    floor_ms: f64,
    /// Whether the timings must not overlap (`after.min_ms > before.max_ms`).
    apart: bool,
}

impl Slowdown {
    /// For a total: under a strict policy any slowdown of the median, and otherwise one of more
    /// than 5 ms whose timings do not overlap.
    fn of_total(policy: BenchmarkPolicy) -> Self {
        let strict = policy == BenchmarkPolicy::RequireSpeedup;
        Self {
            floor_ms: if strict { 0.0 } else { 5.0 },
            apart: !strict,
        }
    }

    /// For one workload of several, whose own noise is larger than a total's: timings that do
    /// not overlap always, and more than 5 ms unless the policy is strict.
    fn of_workload(policy: BenchmarkPolicy) -> Self {
        Self {
            floor_ms: if policy == BenchmarkPolicy::RequireSpeedup {
                0.0
            } else {
                5.0
            },
            apart: true,
        }
    }
}

/// Rejects a slowdown of more than 15% in the median that also shows what `rule` asks for.
fn check_slowdown(before: &Timing, after: &Timing, rule: Slowdown) -> Result<(), String> {
    if before.median_ms > 0.0
        && after.median_ms > before.median_ms * MAX_SLOWDOWN
        && after.median_ms - before.median_ms > rule.floor_ms
        && (!rule.apart || after.min_ms > before.max_ms)
    {
        return Err(format!(
            "Benchmark regressed from {:.2} ms to {:.2} ms ({:.2}x slower).",
            before.median_ms,
            after.median_ms,
            after.median_ms / before.median_ms
        ));
    }
    Ok(())
}

/// Rejects a benchmark comparison unless median duration drops by at least 2% and the timing
/// intervals do not overlap (`after.max_ms < before.min_ms`), classifying the rejection kind.
fn check_speedup_classified(before: &Timing, after: &Timing) -> Result<(), (&'static str, String)> {
    if before.median_ms > 0.0 && after.median_ms > before.median_ms * MIN_SPEEDUP {
        return Err((
            "insufficient_speedup",
            format!(
                "Benchmark median went from {:.2} ms to {:.2} ms (needs at least 2% speedup).",
                before.median_ms, after.median_ms
            ),
        ));
    }
    if before.median_ms > 0.0 && after.max_ms >= before.min_ms {
        return Err((
            "inconclusive_overlap",
            format!(
                "Benchmark intervals overlapped (before {:.2}-{:.2} ms, after {:.2}-{:.2} ms); speedup is within run-to-run noise.",
                before.min_ms, before.max_ms, after.min_ms, after.max_ms
            ),
        ));
    }
    Ok(())
}

/// Why a gate cannot judge a fix that cites `findings`, when the commit before the fix lacks
/// any of them. Such an id cannot be gone after the fix either, so without this rule the gate
/// would count it as removed and keep a fix that removed nothing.
pub(super) fn cited_missing(findings: &[String], before: &BTreeSet<String>) -> Option<String> {
    let missing: Vec<&str> = (findings.iter())
        .filter(|id| !before.contains(*id))
        .map(String::as_str)
        .collect();
    (!missing.is_empty()).then(|| {
        format!(
            "The commit before the fix has no finding {}, so the gate cannot tell whether the fix removed it. Drop the fix, and plan it again with the ids that the ledger prints now.",
            missing.join(", ")
        )
    })
}

/// What a gate found, with no file or command in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Compared {
    pub(super) fixed: Vec<String>,
    pub(super) added: Vec<String>,
}

/// All measurements that [`judge_fix`] evaluates without touching files or commands.
#[derive(Debug)]
pub(super) struct GateEvidence<'a> {
    pub(super) workflow: WorkflowId,
    /// The paths of the run, from the top of the repository.
    pub(super) paths: &'a [String],
    /// Files outside `paths` that the plan declared for this fix.
    pub(super) outside: &'a [String],
    pub(super) findings: &'a [String],
    pub(super) questions: &'a [String],
    pub(super) goal: Option<Goal>,
    pub(super) before: &'a BTreeSet<String>,
    pub(super) after: &'a BTreeSet<String>,
    pub(super) broken: &'a [String],
    pub(super) lines: (usize, usize),
    pub(super) timing: Option<(&'a BenchTiming, &'a BenchTiming)>,
    pub(super) changed_files: &'a BTreeSet<String>,
    pub(super) checklist_before: &'a BTreeMap<String, String>,
}

/// A path from the top of the repository without `./` in front or `/` behind.
fn trimmed_path(path: &str) -> &str {
    let path = path.trim_end_matches('/');
    path.strip_prefix("./").unwrap_or(path)
}

/// Whether `file` is a relative path that stays inside the repository.
pub(super) fn is_repository_file(file: &str) -> bool {
    let file = trimmed_path(file);
    !file.is_empty()
        && !file.starts_with('/')
        && file.split('/').all(|part| !part.is_empty() && part != "..")
}

/// Whether `file` is `path` or lies under the folder `path`. The path `.` holds every file.
fn is_under_path(file: &str, path: &str) -> bool {
    let (file, path) = (trimmed_path(file), trimmed_path(path));
    path.is_empty()
        || path == "."
        || file == path
        || file
            .strip_prefix(path)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// The changed files that lie outside every path of the run and that the fix did not declare.
fn undeclared_outside_files<'a>(evidence: &GateEvidence<'a>) -> Vec<&'a str> {
    (evidence.changed_files.iter())
        .map(String::as_str)
        .filter(|file| !evidence.paths.iter().any(|path| is_under_path(file, path)))
        .filter(|file| {
            !evidence
                .outside
                .iter()
                .any(|path| is_under_path(file, path))
        })
        .collect()
}

/// What to tell the user a fix that waits for approval does.
pub(super) fn approval_reason(outside: &[String]) -> String {
    if outside.is_empty() {
        "changes what callers or users see".to_owned()
    } else {
        format!(
            "changes files outside the paths of the run ({})",
            outside.join(", ")
        )
    }
}

/// Verifies that every cited checklist item existed before the fix and, for a design fix,
/// that the commit modified at least one file owning a cited item.
fn check_design_questions(evidence: &GateEvidence<'_>) -> Result<(), String> {
    let missing_questions: Vec<&str> = (evidence.questions.iter())
        .filter(|item| !evidence.checklist_before.contains_key(*item))
        .map(String::as_str)
        .collect();
    if !missing_questions.is_empty() {
        return Err(format!(
            "The commit before the fix has no checklist item {}, so the gate cannot verify it. Drop the fix and plan it again.",
            missing_questions.join(", ")
        ));
    }
    let allows_without_design = evidence
        .workflow
        .spec()
        .checklist
        .allows_questions_without_design_goal();
    if (evidence.findings.is_empty() || !allows_without_design)
        && (!evidence.questions.is_empty() || evidence.goal == Some(Goal::Design))
    {
        if evidence.questions.is_empty() {
            return Err("A design fix must name at least one checklist item.".to_owned());
        }
        let touches_figure = (evidence.questions.iter()).any(|item| {
            evidence
                .checklist_before
                .get(item)
                .is_some_and(|file| evidence.changed_files.contains(file))
        });
        if !touches_figure {
            let owned: BTreeSet<&str> = (evidence.questions.iter())
                .filter_map(|item| evidence.checklist_before.get(item).map(String::as_str))
                .collect();
            return Err(format!(
                "The design fix did not change any file owning its checklist items ({}).",
                owned.into_iter().collect::<Vec<_>>().join(", ")
            ));
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JudgeScope {
    StaticPrecheck,
    Full,
}

/// Whether a fix is kept. `before` and `after` hold the ids of the findings at the commit
/// before the fix and after it, and `broken` the checks that passed at the start and fail now.
pub(super) fn judge_fix(evidence: &GateEvidence<'_>) -> Result<Compared, String> {
    judge_fix_scoped(evidence, JudgeScope::Full)
}

fn judge_fix_scoped(evidence: &GateEvidence<'_>, scope: JudgeScope) -> Result<Compared, String> {
    if scope == JudgeScope::Full && !evidence.broken.is_empty() {
        return Err(format!(
            "These checks passed at the start and fail now: {}.",
            evidence.broken.join("; ")
        ));
    }
    let undeclared = undeclared_outside_files(evidence);
    if !undeclared.is_empty() {
        return Err(format!(
            "The commit changes files outside the paths of the run that the fix did not declare: {}. Restore them, or drop the fix and plan it again with these files in `\"outside\"`.",
            undeclared.join(", ")
        ));
    }
    if let Some(reason) = cited_missing(evidence.findings, evidence.before) {
        return Err(reason);
    }
    let spec = evidence.workflow.spec();
    let finding_removed = evidence
        .findings
        .iter()
        .any(|id| !evidence.after.contains(id));
    let strict_removal = spec.checklist.strict_finding_removal();
    if !evidence.findings.is_empty()
        && !finding_removed
        && (strict_removal || evidence.goal.is_none())
    {
        return Err("None of the findings the fix was to remove is gone.".to_owned());
    }
    if evidence.after.len() > evidence.before.len() {
        return Err(format!(
            "The count of findings rose from {} to {}. The new ones: {}.",
            evidence.before.len(),
            evidence.after.len(),
            evidence
                .after
                .difference(evidence.before)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    check_design_questions(evidence)?;
    if let Some(goal) = evidence.goal {
        let (lines_before, lines_after) = evidence.lines;
        if matches!(goal, Goal::Shorter | Goal::Both) && lines_after >= lines_before {
            return Err(format!(
                "The goal is shorter code, but lines went from {lines_before} to {lines_after}."
            ));
        }
    }
    if scope == JudgeScope::Full {
        let wants_faster = evidence
            .goal
            .is_some_and(|goal| matches!(goal, Goal::Faster | Goal::Both));
        match evidence.timing {
            None if wants_faster => {
                return Err(
                    "The goal is faster code, which needs `--bench` or `--adapter` on `start`."
                        .to_owned(),
                );
            }
            None => {}
            Some((before, after)) => judge_timing(
                before,
                after,
                if wants_faster || spec.benchmark.requires_speedup() {
                    Speedup::Required
                } else {
                    Speedup::Optional
                },
                spec.benchmark,
            )?,
        }
    }
    Ok(Compared {
        fixed: evidence
            .before
            .difference(evidence.after)
            .cloned()
            .collect(),
        added: evidence
            .after
            .difference(evidence.before)
            .cloned()
            .collect(),
    })
}

/// Fails unless `id` is the open fix, and the user said yes to it when it changes an interface.
pub(super) fn check_gate(journal: &RunJournal, id: &str) -> Result<()> {
    let open = journal.open().map(|open| open.id.clone());
    ensure!(
        open.as_deref() == Some(id),
        "the fix that is open is {}",
        open.as_deref().unwrap_or("none")
    );
    let asked = (journal.open())
        .filter(|fix| (fix.changes_interface || !fix.outside.is_empty()) && !fix.approved)
        .map(|fix| approval_reason(&fix.outside));
    if let Some(reason) = asked {
        bail!("the fix {id} {reason}, and the user has not said yes. Ask the user first");
    }
    Ok(())
}

/// What a gate measures of the commit that is checked out. The fields match `GateOutput`.
#[derive(Debug, Serialize)]
pub(super) struct MeasuredGate {
    pub(super) commit: String,
    /// The checks that passed at the start and fail now, each with the end of its output.
    pub(super) broken: Vec<String>,
    /// The ids of the findings at the commit the run stands at.
    pub(super) before: BTreeSet<String>,
    /// The ids of the findings of today.
    pub(super) after: BTreeSet<String>,
    pub(super) lines_before: usize,
    pub(super) lines_after: usize,
    pub(super) timing: Option<(BenchTiming, BenchTiming)>,
    pub(super) changed_files: BTreeSet<String>,
    pub(super) checklist_before: BTreeMap<String, String>,
    /// The findings that commits outside the run added before a pinned fix commit.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub(super) outside_added: BTreeSet<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) feature_before: Option<FeatureEvidence>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) feature_after: Option<FeatureEvidence>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) model_before: Option<ModelEvidence>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) model_after: Option<ModelEvidence>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) chart_before: Option<ChartEvidence>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) chart_after: Option<ChartEvidence>,
}

#[derive(Default)]
struct GateChecks {
    broken: Vec<String>,
    timing: Option<(BenchTiming, BenchTiming)>,
}

fn measure_gate_checks(
    journal: &RunJournal,
    workflow: WorkflowId,
    top: &Path,
    staged: Option<&str>,
) -> Result<GateChecks> {
    if journal.checks.is_empty() && journal.bench.is_none() {
        return Ok(GateChecks::default());
    }
    let probe = |folder: &Path| -> Result<_> {
        let broken = broken_checks_in(
            folder,
            workflow,
            journal
                .checks
                .iter()
                .map(|check| (check.command.as_str(), check.passed)),
        );
        let timing = if broken.is_empty()
            && let Some(bench) = &journal.bench
        {
            Some((
                bench.current.clone(),
                measure_workload_in(folder, bench.source, &bench.command, bench.runs)?,
            ))
        } else {
            None
        };
        Ok(GateChecks { broken, timing })
    };
    if let Some(commit) = staged {
        super::at_commit(&[top.to_path_buf()], top, commit, |_, tree, _| {
            probe(tree.top.context("staged checkout has no root")?)
        })?
        .context("staged checkout is missing")
    } else {
        probe(top)
    }
}

/// Whether the rules that need no check and no benchmark already turn the open fix away, so
/// that a gate skips the checks of a fix it cannot keep.
fn static_precheck_failed(
    journal: &RunJournal,
    workflow: WorkflowId,
    (before, after): (&BTreeSet<String>, &BTreeSet<String>),
    lines: (usize, usize),
    changed: &BTreeSet<String>,
    gate_checklist: &BTreeMap<String, String>,
) -> bool {
    journal.open().is_some_and(|open| {
        let paths: Vec<String> = journal
            .paths
            .iter()
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .collect();
        judge_fix_scoped(
            &GateEvidence {
                workflow,
                paths: &paths,
                outside: &open.outside,
                findings: &open.findings,
                questions: &open.questions,
                goal: open.goal,
                before,
                after,
                broken: &[],
                lines,
                timing: None,
                changed_files: changed,
                checklist_before: gate_checklist,
            },
            JudgeScope::StaticPrecheck,
        )
        .is_err()
    })
}

/// The `broken` checks that pass at `baseline`, the commit before a pinned fix. A check that
/// fails there as well was broken by an earlier commit, so it is named on stderr and left out.
fn without_inherited_breakage(
    journal: &RunJournal,
    workflow: WorkflowId,
    top: &Path,
    baseline: &str,
    mut broken: Vec<String>,
) -> Result<Vec<String>> {
    if broken.is_empty() {
        return Ok(broken);
    }
    let broken_before = super::at_commit(&[top.to_path_buf()], top, baseline, |_, tree, _| {
        Ok(broken_checks_in(
            tree.top.context("baseline checkout has no root")?,
            workflow,
            journal
                .checks
                .iter()
                .map(|check| (check.command.as_str(), check.passed)),
        ))
    })?
    .unwrap_or_default();
    let already: BTreeSet<&str> = broken_before
        .iter()
        .map(|report| broken_check_command(report))
        .collect();
    broken.retain(|report| {
        let inherited = already.contains(broken_check_command(report));
        if inherited {
            eprintln!(
                "xpd: the check `{}` already fails at {baseline}, the commit before the fix, so the gate does not hold it against the fix",
                broken_check_command(report)
            );
        }
        !inherited
    });
    Ok(broken)
}

/// Measures the selected tree against the commit the run stands at.
pub(super) fn measure_gate(
    journal: &RunJournal,
    workspace: &RunWorkspace,
    found: SurveyProbe<'_>,
    workflow: WorkflowId,
    mode: GateMode,
) -> Result<MeasuredGate> {
    let current = &journal.current;
    let top = &workspace.top;
    let commit = match mode {
        GateMode::Committed => {
            workspace.clean()?;
            let head = workspace.head()?;
            ensure!(&head != current, "no commit was made since {current}");
            head
        }
        GateMode::WorkingTree | GateMode::Staged => {
            let (snapshot, label) = if mode == GateMode::WorkingTree {
                (
                    snapshot_working_tree(top, current, &journal.paths)?,
                    "working-tree",
                )
            } else {
                (snapshot_staged(top, current)?, "staged")
            };
            ensure!(
                commit_tree_oid(top, &snapshot)? != commit_tree_oid(top, current)?,
                "no {label} changes were made since {current}"
            );
            snapshot
        }
    };
    let staged = (mode == GateMode::Staged).then_some(commit.as_str());
    let mut changed = diff_changed_files(top, current, &commit)?;
    if let Some(commit) = staged {
        let staged_files = diff_changed_files(top, &workspace.head()?, commit)?;
        changed.retain(|file| staged_files.contains(file));
        ensure!(
            !changed.is_empty(),
            "no staged changes were made since {current}"
        );
    }
    let (before, checklist_before, evidence_before) = found(journal, Some(current))?;
    let (after, checklist_after, evidence_after) = found(journal, staged)?;
    let lines_before = journal.current_lines;
    let lines_after = if let Some(commit) = staged {
        count_lines_at_commit(top, commit, &journal.paths)?
    } else {
        count_lines(&journal.paths)
    };
    let gate_checklist =
        gate_checklist_files(workflow, checklist_before, &checklist_after, &changed);
    let static_failed = static_precheck_failed(
        journal,
        workflow,
        (&before, &after),
        (lines_before, lines_after),
        &changed,
        &gate_checklist,
    );
    let GateChecks { broken, timing } = if static_failed {
        GateChecks::default()
    } else {
        measure_gate_checks(journal, workflow, top, staged)?
    };
    Ok(MeasuredGate {
        commit,
        broken,
        before,
        after,
        lines_before,
        lines_after,
        timing,
        checklist_before: gate_checklist,
        changed_files: changed,
        outside_added: BTreeSet::new(),
        feature_before: evidence_before.feature,
        feature_after: evidence_after.feature,
        model_before: evidence_before.model,
        model_after: evidence_after.model,
        chart_before: evidence_before.chart,
        chart_after: evidence_after.chart,
    })
}

/// The full hash of the commit that `rev` names.
fn resolve_commit(top: &Path, rev: &str) -> Result<String> {
    let resolved = crate::git::output(
        top,
        &["rev-parse", "--verify", &format!("{rev}^{{commit}}")],
    )
    .with_context(|| format!("{rev} names no commit"))?;
    Ok(resolved.trim().to_owned())
}

/// Whether `ancestor` is `commit` or comes before it in history.
fn is_ancestor_commit(top: &Path, ancestor: &str, commit: &str) -> bool {
    std::process::Command::new("git")
        .current_dir(top)
        .args(["merge-base", "--is-ancestor", ancestor, commit])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// The command of a broken check, which is the first line of its report.
fn broken_check_command(report: &str) -> &str {
    report.lines().next().unwrap_or(report)
}

/// Measures the one commit `rev` against its parent, for a checkout where commits of other
/// writers land between the commit the run stands at and the fix.
///
/// The findings of both sides come from the two commits, never from the working tree, so
/// edits and commits of other writers stay out of the comparison. The checks run in place
/// when the checkout is exactly the fix commit, and in a copy of the commit otherwise. A
/// check that the parent commit breaks as well is not held against the fix.
pub(super) fn measure_pinned_gate(
    journal: &RunJournal,
    workspace: &RunWorkspace,
    found: SurveyProbe<'_>,
    workflow: WorkflowId,
    rev: &str,
) -> Result<MeasuredGate> {
    let current = &journal.current;
    let top = &workspace.top;
    let commit = resolve_commit(top, rev)?;
    ensure!(&commit != current, "no commit was made since {current}");
    let baseline = resolve_commit(top, &format!("{commit}^")).with_context(|| {
        format!("{commit} has no parent commit, so the gate has nothing to compare it with")
    })?;
    ensure!(
        is_ancestor_commit(top, current, &baseline),
        "the commit {commit} does not come after {current}, where the run stands"
    );
    let head = workspace.head()?;
    ensure!(
        is_ancestor_commit(top, &commit, &head),
        "the commit {commit} is not part of the branch that is checked out"
    );
    let changed = diff_changed_files(top, &baseline, &commit)?;
    let (before, checklist_before, evidence_before) = found(journal, Some(&baseline))?;
    let (after, checklist_after, evidence_after) = found(journal, Some(&commit))?;
    let outside_added = if &baseline == current {
        BTreeSet::new()
    } else {
        let (stood, _, _) = found(journal, Some(current))?;
        before.difference(&stood).cloned().collect()
    };
    let lines_before = count_lines_at_commit(top, &baseline, &journal.paths)?;
    let lines_after = count_lines_at_commit(top, &commit, &journal.paths)?;
    let gate_checklist =
        gate_checklist_files(workflow, checklist_before, &checklist_after, &changed);
    let static_failed = static_precheck_failed(
        journal,
        workflow,
        (&before, &after),
        (lines_before, lines_after),
        &changed,
        &gate_checklist,
    );
    let GateChecks { broken, timing } = if static_failed {
        GateChecks::default()
    } else {
        let in_place = head == commit && workspace.clean().is_ok();
        measure_gate_checks(
            journal,
            workflow,
            top,
            (!in_place).then_some(commit.as_str()),
        )?
    };
    let broken = without_inherited_breakage(journal, workflow, top, &baseline, broken)?;
    Ok(MeasuredGate {
        commit,
        broken,
        before,
        after,
        lines_before,
        lines_after,
        timing,
        checklist_before: gate_checklist,
        changed_files: changed,
        outside_added,
        feature_before: evidence_before.feature,
        feature_after: evidence_after.feature,
        model_before: evidence_before.model,
        model_after: evidence_after.model,
        chart_before: evidence_before.chart,
        chart_after: evidence_after.chart,
    })
}

/// Maps each checklist item before a fix to the owning file checked against `changed`.
pub(super) fn gate_checklist_files(
    workflow: WorkflowId,
    before: ChecklistOwners,
    after: &ChecklistOwners,
    changed: &BTreeSet<String>,
) -> BTreeMap<String, String> {
    let mut files = super::checklist_files(before);
    if workflow.spec().feature_evidence == FeatureEvidencePolicy::FoldAblation {
        for (id, file) in &mut files {
            if let Some(owner) = after.get(id).filter(|owner| changed.contains(&owner.file)) {
                file.clone_from(&owner.file);
            }
        }
    }
    files
}

/// What `finish` measures across the start commit and the current tree.
#[derive(Debug)]
pub(super) struct MeasuredFinish {
    /// The ids of the findings at the commit the run started from.
    pub(super) before: BTreeSet<String>,
    /// The ids of the findings of today.
    pub(super) after: BTreeSet<String>,
    /// The ids in `after` that are advice, which `finish` never asks a reason for.
    pub(super) advice: BTreeSet<String>,
    /// The lines of code of today in the paths of the run.
    pub(super) current_lines: usize,
    /// The checklist item ids of today.
    pub(super) checklist_after: ChecklistOwners,
    pub(super) feature_evidence: Option<FeatureEvidence>,
    pub(super) model_evidence: Option<ModelEvidence>,
    pub(super) chart_evidence: Option<ChartEvidence>,
    pub(super) stale: BTreeSet<String>,
}

/// Measures the files of today against the commit the run started from.
pub(super) fn measure_finish(
    journal: &RunJournal,
    workspace: &RunWorkspace,
    found: SurveyProbe<'_>,
) -> Result<MeasuredFinish> {
    if let Some(open) = journal.open() {
        bail!("the fix {} is still open", open.id);
    }
    if !journal.working_tree {
        workspace.clean()?;
    }
    let (before, _, _) = found(journal, Some(&journal.base))?;
    let (after, checklist, evidence) = found(journal, None)?;
    let mut stale = plan_invalidation(
        journal.feature_evidence.as_ref(),
        evidence.feature.as_ref(),
        &[],
    )?;
    stale.extend(model_evidence::plan_invalidation(
        journal.model_evidence.as_ref(),
        evidence.model.as_ref(),
        &[],
    )?);
    stale.extend(chart_evidence::plan_invalidation(
        journal.chart_evidence.as_ref(),
        evidence.chart.as_ref(),
        &[],
        &[],
    )?);
    Ok(MeasuredFinish {
        before,
        after,
        advice: evidence.advice,
        current_lines: count_lines(&journal.paths),
        checklist_after: checklist,
        feature_evidence: evidence.feature,
        model_evidence: evidence.model,
        chart_evidence: evidence.chart,
        stale,
    })
}

/// The findings that block `finish` because they lack a recorded exception.
///
/// For `charts` runs (where `chart_evidence` is present), every remaining mechanical finding in
/// `after` must be fixed or explicitly accepted; other workflows block on newly introduced findings.
pub(super) fn unexplained_findings<'s>(
    journal: &RunJournal,
    surveyed: &'s MeasuredFinish,
) -> Vec<&'s str> {
    if surveyed.chart_evidence.is_some() {
        surveyed
            .after
            .iter()
            .filter(|id| !journal.accepted.contains_key(*id))
            .map(String::as_str)
            .collect()
    } else {
        (surveyed.after.difference(&surveyed.before))
            .filter(|id| !surveyed.advice.contains(*id))
            .filter(|id| !journal.accepted.contains_key(*id))
            .filter(|id| !journal.outside_added.contains(*id))
            .map(String::as_str)
            .collect()
    }
}

/// The checklist items of today that have no recorded fix or verdict.
pub(super) fn unanswered_checklist<'s>(
    journal: &RunJournal,
    surveyed: &'s MeasuredFinish,
) -> Vec<&'s str> {
    surveyed
        .checklist_after
        .iter()
        .filter(|(item, owner)| {
            match journal
                .answered
                .get(*item)
                .filter(|_| !surveyed.stale.contains(*item))
            {
                None => true,
                Some(AnswerRecord::NotApplicable { .. }) => false,
                Some(_) => owner.requires_na,
            }
        })
        .map(|(item, _)| item.as_str())
        .collect()
}

/// Prints unexplained findings without recorded reasons to stderr.
pub(super) fn report_unexplained(surveyed: &MeasuredFinish, unexplained: &[&str]) {
    let prefix = if surveyed.chart_evidence.is_some() {
        "xpd: these chart findings remain unresolved and have no accepted reason"
    } else {
        "xpd: these findings are new since the start and have no reason"
    };
    eprintln!(
        "{prefix}: {}. Remove them, or accept them in a plan",
        unexplained.join(", ")
    );
}

/// Prints remaining unanswered checklist items to stderr.
pub(super) fn report_unanswered(unanswered: &[&str]) {
    eprintln!(
        "xpd: these checklist items are unanswered: {}. Address them in a fix, or answer them in a plan",
        unanswered.join(", ")
    );
}

/// Prints what a finished run changed, from the start commit to the files of today.
pub(super) fn report_finish(journal: &RunJournal, surveyed: &MeasuredFinish) {
    let MeasuredFinish {
        before,
        after,
        current_lines,
        ..
    } = surveyed;
    let bench_summary = journal.bench.as_ref().map_or_else(String::new, |bench| {
        format!(
            ", bench {}",
            format_speedup(&bench.baseline, &bench.current)
        )
    });
    let fixed = before.difference(after).count();
    let added = after.difference(before).count();
    let accepted = after
        .iter()
        .filter(|id| journal.accepted.contains_key(*id))
        .count();
    let unexplained = after
        .iter()
        .filter(|id| !journal.accepted.contains_key(*id) && !surveyed.advice.contains(*id))
        .count();
    let advice = after.intersection(&surveyed.advice).count();
    let advice_summary = if advice > 0 {
        format!(", {advice} advice that no run has to clear")
    } else {
        String::new()
    };
    let outside = after
        .iter()
        .filter(|id| journal.outside_added.contains(*id))
        .count();
    if outside > 0 {
        eprintln!(
            "xpd: {outside} of the findings now came from commits outside the run. `xpd audit --strict-clean` still reports them"
        );
    }
    eprintln!(
        "xpd: {} findings at the start, {} now: {fixed} fixed, {added} added, {accepted} accepted, {unexplained} left without a reason{advice_summary}; lines {} -> {current_lines}{bench_summary}",
        before.len(),
        after.len(),
        journal.was_lines,
    );
}
