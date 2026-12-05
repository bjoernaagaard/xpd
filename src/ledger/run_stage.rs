//! CLI stage subcommands and stage execution glue for recorded ledger runs.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Result, ensure};
use serde::Serialize;

use crate::optimize::pytest_capture::read_pytest_capture;
use crate::optimize::pytest_comparison::{
    PytestComparison, PytestFinishRecord, WorkloadAcknowledgement, WorkloadVerdict,
    collect_changed_test_blobs, compare_snapshots,
};
use crate::output::Format;

use super::chart_evidence::ChartEvidence;
use super::durable::start_command;
use super::durable_store::{
    LatestRun, LocalMeasurements, RunStanding, WAIT, WorktreeRunStore, command_id,
    convert_json_shape, journal_of, migrate_legacy_journal, migrated_path, open_run,
    quiet_runtime_logs, remove_if_present, require_applied_receipt,
};
use super::fact_cache::{
    ChecklistScope, CommitSurveySnapshot, load_commit_snapshot, save_commit_snapshot,
};
use super::feature_evidence::FeatureEvidence;
use super::gate_judge::{
    check_gate, measure_finish, measure_gate, measure_pinned_gate, report_finish,
    report_unanswered, report_unexplained, unanswered_checklist, unexplained_findings,
};
use super::model_evidence::ModelEvidence;
use super::orchestration::{
    Command, FinishOutput, Receipt, ReceiptOutcome, RunStartInput, ValidatePlanOutput,
};
use super::packets::ReviewCoverage;
use super::question_catalog::QuestionCatalog;
use super::run_journal::{RunJournal, plan_text, read_plan};
use super::run_probes::{
    GateMode, ModuleReviewScope, Renamed, RunWorkspace, StageEvidence, StartMode, SurveyProbe,
    SurveyedFindings, build_initial_journal, require_current_tree, require_locked_feature_head,
    validate_start_adapter,
};
use super::workflow_registry::{
    ChartEvidencePolicy, ChecklistPolicy, FeatureEvidencePolicy, ModelEvidencePolicy, WorkflowId,
};
use super::{AdapterPolicy, LedgerKind, SurveyOutput, Tree, at_commit, at_commit_in_memory};

/// A stage of a recorded ledger run.
#[derive(Debug, clap::Subcommand)]
pub(crate) enum Action {
    /// Start a run: record the commit it starts from, the paths, line count, checks and optional
    /// benchmark of the project.
    Start {
        /// Files or directories to measure, inside one git repository.
        #[arg(default_value = ".")]
        paths: Vec<PathBuf>,
        /// A command that exits 0 when the project is sound, such as its tests. Repeat the flag
        /// for more than one. Each runs now, and again at every gate.
        #[arg(long = "check", value_name = "COMMAND")]
        checks: Vec<String>,
        /// A command that runs a representative workload to time before and after each fix.
        /// Measured with one warmup run and `--bench-runs` timed runs.
        #[arg(long, value_name = "COMMAND")]
        bench: Option<String>,
        /// How many timed runs each benchmark measurement takes.
        #[arg(long, default_value_t = 5)]
        bench_runs: usize,
        /// A Python adapter file or shell command that emits runtime measurements.
        #[arg(long, value_name = "ADAPTER")]
        adapter: Option<String>,
        /// Target column for data-prep.
        #[arg(long, value_name = "COLUMN")]
        target: Option<String>,
        /// Require checklist review across every surveyed module, not only modules with findings.
        #[arg(long)]
        all_modules: bool,
        /// Snapshot current files and allow a dirty working tree. HEAD and the index stay in place.
        #[arg(long)]
        working_tree: bool,
        /// Replace a run that is not finished.
        #[arg(long)]
        restart: bool,
        /// Optional version 1 pytest capture manifest recorded on the baseline commit (`optimize` only).
        #[arg(long, value_name = "MANIFEST")]
        pytest_capture: Option<PathBuf>,
    },
    /// Record the plan of a round: the fixes in order, and the findings that are right as they
    /// are.
    ///
    /// The file holds JSON such as
    /// `{"fixes": [{"id": "one-price-rule", "title": "...", "findings": ["d81b64d1"],
    /// "changes_interface": false}], "accepted": [{"finding": "cc6bc6e7", "reason": "..."}]}`.
    /// A fix with no static finding id may set `"goal": "shorter"`, `"faster"` or `"both"` so
    /// the gate measures line count and `--bench` timing. A fix that settles checklist items
    /// sets `"goal": "design"` and names the items in `"questions"`. Every other checklist item
    /// needs a verdict before `finish`, as in
    /// `"answered": [{"item": "pkg/prices.py/copies-together", "verdict": "pass", "reason": "..."}]`,
    /// where the verdict is `pass`, `na` or `accepted`. A fix may change only files under the
    /// paths of the run. Name any other file it must change in `"outside": ["tests/test_prices.py"]`,
    /// from the top of the repository. Such a fix waits for `approve`, and the gate fails a commit
    /// that changes an outside file the plan did not name. Record the plan before you edit, since
    /// it names findings of the tree as it is now.
    Plan {
        /// The JSON file of the plan, or `-` for stdin.
        file: PathBuf,
    },
    /// Record that the user said yes to a fix that changes what callers or users see, or that
    /// changes files outside the paths of the run.
    Approve { fix: String },
    /// Gate a fix: run the checks, time `--bench` when set, count lines and
    /// compare the findings with the commit before it. Exit 1 when the fix is not kept.
    Gate {
        fix: String,
        /// Gate current working-tree changes as a snapshot without committing.
        #[arg(long, conflicts_with = "staged")]
        working_tree: bool,
        /// Gate only staged index changes as a snapshot without committing.
        #[arg(long, conflicts_with = "working_tree")]
        staged: bool,
        /// Gate this one commit against its parent, leaving out what other writers commit or
        /// edit in the same checkout.
        #[arg(long, value_name = "REV", conflicts_with_all = ["working_tree", "staged"])]
        commit: Option<String>,
    },
    /// Record that a fix was given up, after its files were restored.
    Drop {
        fix: String,
        /// Why the fix was given up.
        #[arg(long)]
        reason: String,
    },
    /// Print the run and the stage that comes next.
    Status,
    /// End the run: compare findings, line count and benchmark timing with the start commit.
    /// Exit 1 while a fix is open or a new finding has no reason.
    Finish {
        /// Version 1 pytest capture manifest recorded on the evaluated candidate commit (`optimize` only).
        #[arg(long, value_name = "MANIFEST")]
        pytest_capture: Option<PathBuf>,
        /// Canonical comparison digest acknowledging a reviewed workload change (`optimize` only).
        #[arg(long, value_name = "DIGEST")]
        ack_workload: Option<String>,
        /// Non-empty explanation recorded alongside `--ack-workload` (`optimize` only).
        #[arg(long, value_name = "TEXT")]
        reason: Option<String>,
    },
}

fn validate_action_flags(workflow: WorkflowId, action: &Action) -> Result<()> {
    let spec = workflow.spec();
    ensure!(
        spec.adapter.allows_target_flag()
            || !matches!(
                action,
                Action::Start {
                    target: Some(_),
                    ..
                }
            ),
        "--target is only available for xpd data-prep"
    );
    ensure!(
        spec.checklist == ChecklistPolicy::ModuleQuestions
            || !matches!(
                action,
                Action::Start {
                    all_modules: true,
                    ..
                }
            ),
        "--all-modules is only available for module-question workflows (discover, dspy, harden, untangle, optimize)"
    );
    ensure!(
        !spec.benchmark.requires_workload()
            || !matches!(
                action,
                Action::Start {
                    bench: None,
                    adapter: None,
                    ..
                }
            ),
        "xpd optimize start requires a real project workload via `--bench \"<command>\"` or `--adapter <file>`; if the project has no runnable benchmark, skip optimize"
    );
    ensure!(
        workflow == WorkflowId::Optimize
            || !matches!(
                action,
                Action::Start {
                    pytest_capture: Some(_),
                    ..
                } | Action::Finish {
                    pytest_capture: Some(_),
                    ..
                } | Action::Finish {
                    ack_workload: Some(_),
                    ..
                } | Action::Finish {
                    reason: Some(_),
                    ..
                }
            ),
        "--pytest-capture, --ack-workload, and --reason are only available for xpd optimize"
    );
    Ok(())
}

fn survey_for_stage<K: LedgerKind, R>(
    workflow: WorkflowId,
    workspace: &RunWorkspace,
    journal: &RunJournal,
    commit: Option<&str>,
    survey: &impl Fn(
        &[PathBuf],
        Tree<'_>,
        Option<&Path>,
        &str,
        Option<&str>,
        AdapterPolicy,
    ) -> Result<SurveyOutput<K, R>>,
) -> Result<SurveyOutput<K, R>> {
    let spec = workflow.spec();
    let top = Some(workspace.top.as_path());
    let adapter = journal.adapter.as_deref();
    let measured_head =
        (!journal.working_tree && spec.head.measures_committed_head() && commit.is_none())
            .then(|| workspace.head())
            .transpose()?;
    let survey_at = |paths: &[PathBuf], files: Tree<'_>, at: &str| {
        let mut output = survey(paths, files, top, at, adapter, AdapterPolicy::Required)?;
        if journal.review_all_modules {
            QuestionCatalog::expand_all_modules(
                workflow,
                paths,
                files,
                top,
                at,
                &mut output.checklist,
            )?;
        }
        Ok(output)
    };
    match commit.or(measured_head.as_deref()) {
        None => {
            let files = Tree {
                top,
                shown_from: None,
            };
            survey_at(&journal.paths, files, "HEAD")
        }
        Some(commit) => {
            let outcome = if adapter.is_none() {
                at_commit_in_memory(&journal.paths, &workspace.top, commit, survey_at)?
            } else {
                at_commit(&journal.paths, &workspace.top, commit, survey_at)?
            };
            outcome.map_or_else(
                || {
                    anyhow::bail!(
                        "commit {commit} holds none of the paths recorded for this {} run",
                        workflow.as_str()
                    )
                },
                Ok,
            )
        }
    }
}

/// Runs one stage of a recorded run for `K::WORKFLOW`, and prints the run with its next stage.
pub(super) fn run_ledger_action<K: LedgerKind, R: Serialize>(
    action: Action,
    format: Format,
    survey: impl Fn(
        &[PathBuf],
        Tree<'_>,
        Option<&Path>,
        &str,
        Option<&str>,
        AdapterPolicy,
    ) -> Result<SurveyOutput<K, R>>,
) -> Result<ExitCode> {
    let workflow = K::WORKFLOW;
    let spec = workflow.spec();
    validate_action_flags(workflow, &action)?;
    let here = std::env::current_dir()?;
    let workspace = RunWorkspace::find(workflow)?;
    let starting = matches!(action, Action::Start { .. });
    if let Action::Start { adapter, .. } = &action {
        validate_start_adapter(workflow, &workspace, &here, adapter.as_deref())?;
    }
    let surveyed = |journal: &RunJournal, commit: Option<&str>| -> Result<SurveyOutput<K, R>> {
        survey_for_stage(workflow, &workspace, journal, commit, &survey)
    };
    let last_head_checklist: RefCell<Option<Vec<(String, String)>>> = RefCell::new(None);
    let found = |journal: &RunJournal, commit: Option<&str>| -> Result<SurveyedFindings> {
        let target_commit = cacheable_target_commit(journal, commit, &workspace);
        if let Some(target_commit) = target_commit.as_deref()
            && let Some((ids, checklist, evidence)) = load_cached_found(
                &workspace.top,
                workflow,
                target_commit,
                journal,
                commit,
                &last_head_checklist,
            )
        {
            if let Some(empty_error) = spec.checklist.empty_inventory_error() {
                ensure!(!starting || !checklist.is_empty(), "{empty_error}");
            }
            return Ok((ids, checklist, evidence));
        }
        let output = surveyed(journal, commit)?;
        let checklist = output.checklist_owners();
        if let Some(empty_error) = spec.checklist.empty_inventory_error() {
            ensure!(!starting || !checklist.is_empty(), "{empty_error}");
        }
        let mut evidence = extract_stage_evidence(spec, &output.read, &output.findings)?;
        evidence.advice = output.advice.iter().map(|entry| entry.id.clone()).collect();
        let ids: BTreeSet<String> = (output.findings.into_iter())
            .chain(output.advice)
            .map(|entry| entry.id)
            .collect();
        if commit.is_none() {
            record_head_checklist(&last_head_checklist, &checklist);
        }
        if let Some(target_commit) = target_commit.as_deref() {
            persist_cached_found(
                &workspace.top,
                workflow,
                target_commit,
                journal,
                &ids,
                &checklist,
                &evidence,
            );
        }
        Ok((ids, checklist, evidence))
    };
    let renamed =
        |journal: &RunJournal, commit: Option<&str>| -> Result<BTreeMap<String, String>> {
            let output = surveyed(journal, commit)?;
            Ok((output.findings.into_iter())
                .chain(output.advice)
                .map(|entry| (entry.legacy_id, entry.id))
                .collect())
        };
    let (journal, kept, pytest_comparison) =
        execute_durable_stage::<K>(action, &workspace, &here, workflow, &found, &renamed)?;
    let cached_pairs = last_head_checklist.into_inner();
    let coverage = compute_stage_coverage(
        workflow,
        &workspace,
        &journal,
        cached_pairs.as_deref(),
        &surveyed,
    );
    print_stage_result(
        workflow,
        format,
        &journal,
        coverage,
        pytest_comparison.as_ref(),
    )?;
    Ok(if kept {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn checklist_scope(journal: &RunJournal) -> ChecklistScope {
    if journal.review_all_modules {
        ChecklistScope::AllModules
    } else {
        ChecklistScope::Active
    }
}

/// The commit whose surveyed findings may be read from and saved to the commit cache: the
/// commit asked for, or a clean `HEAD`. An adapter's findings count too, so `plan` reads the
/// findings that `start` measured on the same commit instead of running the adapter again.
fn cacheable_target_commit(
    journal: &RunJournal,
    commit: Option<&str>,
    workspace: &RunWorkspace,
) -> Option<String> {
    if let Some(commit) = commit {
        Some(commit.to_owned())
    } else if !journal.working_tree && workspace.clean().is_ok() {
        workspace.head().ok()
    } else {
        None
    }
}

fn record_head_checklist(
    slot: &RefCell<Option<Vec<(String, String)>>>,
    checklist: &super::ChecklistOwners,
) {
    let pairs: Vec<(String, String)> = checklist
        .iter()
        .map(|(id, owner)| (id.clone(), owner.file.clone()))
        .collect();
    *slot.borrow_mut() = Some(pairs);
}

fn load_cached_found(
    top: &Path,
    workflow: WorkflowId,
    target_commit: &str,
    journal: &RunJournal,
    commit: Option<&str>,
    last_head_checklist: &RefCell<Option<Vec<(String, String)>>>,
) -> Option<SurveyedFindings> {
    let cached = load_commit_snapshot(
        top,
        workflow,
        target_commit,
        &journal.paths,
        checklist_scope(journal),
        journal.adapter.as_deref(),
    )?;
    let checklist: super::ChecklistOwners = cached
        .checklist_owners
        .into_iter()
        .map(|(id, (file, requires_na))| (id, super::ChecklistOwner { file, requires_na }))
        .collect();
    if commit.is_none() {
        record_head_checklist(last_head_checklist, &checklist);
    }
    let evidence = StageEvidence {
        feature: cached.feature_evidence,
        model: cached.model_evidence,
        chart: cached.chart_evidence,
        advice: cached.advice,
    };
    Some((cached.findings, checklist, evidence))
}

fn persist_cached_found(
    top: &Path,
    workflow: WorkflowId,
    target_commit: &str,
    journal: &RunJournal,
    ids: &BTreeSet<String>,
    checklist: &super::ChecklistOwners,
    evidence: &StageEvidence,
) {
    let owners = checklist
        .iter()
        .map(|(id, owner)| (id.clone(), (owner.file.clone(), owner.requires_na)))
        .collect();
    save_commit_snapshot(
        top,
        workflow,
        target_commit,
        &journal.paths,
        checklist_scope(journal),
        journal.adapter.as_deref(),
        &CommitSurveySnapshot {
            findings: ids.clone(),
            checklist_owners: owners,
            feature_evidence: evidence.feature.clone(),
            model_evidence: evidence.model.clone(),
            chart_evidence: evidence.chart.clone(),
            advice: evidence.advice.clone(),
        },
    );
}

fn compute_stage_coverage<K: LedgerKind, R>(
    workflow: WorkflowId,
    workspace: &RunWorkspace,
    journal: &RunJournal,
    already_surveyed: Option<&[(String, String)]>,
    surveyed: &impl Fn(&RunJournal, Option<&str>) -> Result<SurveyOutput<K, R>>,
) -> Option<ReviewCoverage> {
    if workflow.spec().checklist != ChecklistPolicy::ModuleQuestions {
        return None;
    }
    let answered_ids: BTreeSet<String> = journal.answered.keys().cloned().collect();
    if let Some(items) = already_surveyed {
        return ReviewCoverage::from_item_files(items, &answered_ids);
    }
    if !journal.working_tree
        && journal.adapter.is_none()
        && workspace.clean().is_ok()
        && let Ok(head) = workspace.head()
        && let Some(cached) = load_commit_snapshot(
            &workspace.top,
            workflow,
            &head,
            &journal.paths,
            checklist_scope(journal),
            None,
        )
    {
        let items: Vec<(String, String)> = cached
            .checklist_owners
            .into_iter()
            .map(|(id, (file, _))| (id, file))
            .collect();
        return ReviewCoverage::from_item_files(&items, &answered_ids);
    }
    let output = surveyed(journal, None).ok()?;
    ReviewCoverage::from_checklist(&output.checklist, &answered_ids)
}

fn print_stage_result(
    workflow: WorkflowId,
    format: Format,
    journal: &RunJournal,
    coverage: Option<ReviewCoverage>,
    pytest_comparison: Option<&PytestComparison>,
) -> Result<()> {
    match format {
        Format::Json => {
            let mut summary = serde_json::json!({
                "fixed": journal.fixed_count(),
                "accepted": journal.accepted.len(),
            });
            if let Some(coverage) = coverage {
                summary["coverage"] = serde_json::to_value(coverage)?;
            }
            let mut body = serde_json::json!({
                "run": journal,
                "summary": summary,
                "next": journal.next(workflow),
            });
            if let Some(comparison) = pytest_comparison {
                body["pytest_comparison"] = serde_json::to_value(comparison)?;
            }
            println!("{body}");
        }
        Format::Text => {
            print!("{}", journal.text(workflow));
            if let Some(coverage) = coverage {
                println!("  {}", coverage.summary_line());
            }
            if let Some(comparison) = pytest_comparison {
                println!(
                    "  pytest workload comparison: {:?} (digest {})",
                    comparison.verdict, comparison.comparison_digest
                );
                if !comparison.changed_source_blobs.is_empty() {
                    let paths: Vec<&str> = comparison
                        .changed_source_blobs
                        .iter()
                        .map(|blob| blob.path.as_str())
                        .collect();
                    println!("  changed test/config files: {}", paths.join(", "));
                }
                println!("  note: {}", comparison.assertion_equivalence_disclaimer);
            }
        }
    }
    Ok(())
}

fn extract_stage_evidence<K: LedgerKind, R: Serialize>(
    spec: super::workflow_registry::WorkflowSpec,
    read: &R,
    findings: &[super::LedgerEntry<K>],
) -> Result<StageEvidence> {
    let want_feature = spec.feature_evidence == FeatureEvidencePolicy::FoldAblation;
    let want_model = spec.model_evidence == ModelEvidencePolicy::ModelFacts;
    let want_chart = spec.chart_evidence == ChartEvidencePolicy::ChartFacts;
    if !want_feature && !want_model && !want_chart {
        return Ok(StageEvidence::default());
    }
    let read_json = serde_json::to_value(read)?;
    let feature = want_feature
        .then(|| FeatureEvidence::from_read(&read_json))
        .transpose()?;
    let model = want_model
        .then(|| ModelEvidence::from_read(&read_json))
        .transpose()?;
    let chart = if want_chart {
        let findings_json = serde_json::to_value(findings)?;
        Some(ChartEvidence::from_survey(
            spec.id,
            &read_json,
            &findings_json,
        )?)
    } else {
        None
    };
    Ok(StageEvidence {
        feature,
        model,
        chart,
        advice: BTreeSet::new(),
    })
}

/// Runs one stage on the run in the durable store. Returns the run and whether the stage
/// kept what it measured.
fn execute_durable_stage<K: LedgerKind>(
    action: Action,
    workspace: &RunWorkspace,
    here: &Path,
    workflow: WorkflowId,
    found: SurveyProbe<'_>,
    renamed: Renamed<'_>,
) -> Result<(RunJournal, bool, Option<PytestComparison>)> {
    quiet_runtime_logs();
    let store = WorktreeRunStore::open(workspace, workflow)?;
    let _lock = match action {
        Action::Status if !workspace.journal.is_file() => None,
        Action::Status => Some(store.lock_reader(workspace)?),
        _ => Some(store.lock_writer(workspace)?),
    };
    if !matches!(action, Action::Start { restart: true, .. }) {
        migrate_legacy_journal(&store, workspace, renamed)?;
    }
    let latest = store.latest()?;
    if let Action::Start {
        paths,
        checks,
        bench,
        bench_runs,
        adapter,
        target,
        all_modules,
        restart,
        working_tree,
        pytest_capture,
    } = action
    {
        let bench = bench.map(|cmd| (cmd, bench_runs));
        let started = StartedArgs {
            paths: &paths,
            checks,
            bench,
            adapter,
            target,
            all_modules,
            restart,
            pytest_capture: pytest_capture.as_deref(),
            mode: if working_tree {
                StartMode::WorkingTree
            } else {
                StartMode::CleanHead
            },
        };
        let (journal, kept) = start_run(&store, workspace, here, latest.as_ref(), started, found)?;
        return Ok((journal, kept, None));
    }
    let (generation, journal) = open_run(latest.as_ref(), workflow)?;
    let at = RunHandle {
        store: &store,
        workspace,
        generation,
        journal,
    };
    match action {
        Action::Start { .. } => unreachable!("a start returned above"),
        Action::Status => Ok((at.journal, true, None)),
        Action::Plan { file } => {
            let (journal, kept) = plan_run::<K>(&at, &plan_text(here, &file)?, found)?;
            Ok((journal, kept, None))
        }
        Action::Approve { fix } => {
            let (journal, kept) = approve_run(at, fix)?;
            Ok((journal, kept, None))
        }
        Action::Drop { fix, reason } => {
            let (journal, kept) = drop_run(at, fix, reason)?;
            Ok((journal, kept, None))
        }
        Action::Gate {
            fix,
            working_tree,
            staged,
            commit,
        } => {
            let mode = if staged {
                GateMode::Staged
            } else if commit.is_none() && (working_tree || at.journal.working_tree) {
                GateMode::WorkingTree
            } else {
                GateMode::Committed
            };
            let (journal, kept) = gate_run(at, &fix, mode, commit.as_deref(), found)?;
            Ok((journal, kept, None))
        }
        Action::Finish {
            pytest_capture,
            ack_workload,
            reason,
        } => finish_run(
            at,
            here,
            pytest_capture.as_deref(),
            ack_workload.as_deref(),
            reason.as_deref(),
            found,
        ),
    }
}

/// Arguments captured for `start`.
struct StartedArgs<'a> {
    paths: &'a [PathBuf],
    checks: Vec<String>,
    bench: Option<(String, usize)>,
    adapter: Option<String>,
    target: Option<String>,
    all_modules: bool,
    restart: bool,
    pytest_capture: Option<&'a Path>,
    mode: StartMode,
}

/// The open run that a stage works on.
struct RunHandle<'a> {
    store: &'a WorktreeRunStore,
    workspace: &'a RunWorkspace,
    generation: u64,
    journal: RunJournal,
}

impl RunHandle<'_> {
    fn measurements(&self) -> LocalMeasurements {
        self.store.measurements(self.generation)
    }

    fn send(
        &self,
        measurements: LocalMeasurements,
        kind: &str,
        command: Command,
    ) -> Result<(RunJournal, Receipt)> {
        self.store
            .send(self.generation, measurements, kind, command)
    }
}

/// Starts a run at the next generation, after cancelling an open one on `--restart`.
fn start_run(
    store: &WorktreeRunStore,
    workspace: &RunWorkspace,
    here: &Path,
    latest: Option<&LatestRun>,
    started: StartedArgs<'_>,
    found: SurveyProbe<'_>,
) -> Result<(RunJournal, bool)> {
    let cli = store.workflow.cli_path();
    let open = latest.and_then(|latest| {
        matches!(latest.standing, RunStanding::Running(_)).then_some(latest.generation)
    });
    ensure!(
        open.is_none() || started.restart,
        "a run is open. Go on with `xpd {cli} status`, or replace it with --restart"
    );
    let review_scope = if started.all_modules {
        ModuleReviewScope::AllModules
    } else {
        ModuleReviewScope::FindingsOnly
    };
    let journal = build_initial_journal(
        store.workflow,
        workspace,
        here,
        started.paths,
        started.checks,
        started.bench,
        (started.adapter, started.target),
        review_scope,
        started.mode,
        started.pytest_capture,
        found,
    )?;
    if let Some(open) = open {
        store.cancel(open)?;
    }
    let generation = latest.map_or(0, |latest| latest.generation + 1);
    let id = command_id("start");
    let input = RunStartInput {
        command_id: id.clone(),
        command: store.workflow,
        paths: convert_json_shape(&journal.paths)?,
        checks: (journal.checks.iter())
            .map(|check| check.command.clone())
            .collect(),
        bench: (journal.bench.as_ref()).map(|bench| (bench.command.clone(), bench.runs)),
        adapter: journal.adapter.clone(),
        review_all_modules: journal.review_all_modules,
        working_tree: journal.working_tree,
        initial_state: None,
    };
    let measurements = LocalMeasurements {
        baseline: Some((id, convert_json_shape(&journal)?)),
        ..store.measurements(generation)
    };
    let (snapshot, receipt) = start_command(
        &store.config,
        &store.instance(generation),
        measurements.registry(),
        &input,
        WAIT,
    )?;
    require_applied_receipt(&receipt)?;
    if started.restart {
        remove_if_present(&workspace.journal)?;
    }
    remove_if_present(&migrated_path(&workspace.journal))?;
    Ok((journal_of(&snapshot.run)?, true))
}

fn plan_run<K: LedgerKind>(
    at: &RunHandle<'_>,
    text: &str,
    found: SurveyProbe<'_>,
) -> Result<(RunJournal, bool)> {
    let plan = read_plan::<K>(&at.journal, text, at.store.workflow)?;
    require_locked_feature_head(&at.journal, at.workspace)?;
    let (known, checklist, evidence) = found(&at.journal, None)?;
    let measurements = LocalMeasurements {
        known: Some(ValidatePlanOutput {
            known,
            checklist: crate::ledger::checklist_files(checklist),
            feature_evidence: evidence.feature,
            model_evidence: evidence.model,
            chart_evidence: evidence.chart,
        }),
        ..at.measurements()
    };
    let planned = Command::Plan {
        fixes: convert_json_shape(&plan.fixes)?,
        accepted: convert_json_shape(&plan.accepted)?,
        answered: plan.answered,
    };
    let (journal, receipt) = at.send(measurements, "plan", planned)?;
    require_applied_receipt(&receipt)?;
    Ok((journal, true))
}

fn approve_run(mut at: RunHandle<'_>, fix: String) -> Result<(RunJournal, bool)> {
    at.journal.fix_mut(&fix)?;
    let (journal, receipt) = at.send(at.measurements(), "approve", Command::Approve { fix })?;
    require_applied_receipt(&receipt)?;
    Ok((journal, true))
}

fn drop_run(mut at: RunHandle<'_>, fix: String, reason: String) -> Result<(RunJournal, bool)> {
    let current = &at.journal.current;
    let head = if at.journal.working_tree {
        require_current_tree(&at.journal, at.workspace)?;
        current.clone()
    } else {
        let head = at.workspace.head()?;
        ensure!(
            head == *current,
            "the commit is not {current}, where the run stands. Restore it with `git reset --hard {current}`"
        );
        head
    };
    at.journal.fix_mut(&fix)?;
    let dropped = Command::Drop { fix, reason, head };
    let (journal, receipt) = at.send(at.measurements(), "drop", dropped)?;
    require_applied_receipt(&receipt)?;
    Ok((journal, true))
}

/// Gates the fix `fix`. A gate that the run judged and did not keep returns `false`, and any
/// other rejection is an error.
fn gate_run(
    mut at: RunHandle<'_>,
    fix: &str,
    mode: GateMode,
    pinned: Option<&str>,
    found: SurveyProbe<'_>,
) -> Result<(RunJournal, bool)> {
    check_gate(&at.journal, fix)?;
    let failed_before = gate_attempts(&at.journal, fix);
    at.journal.working_tree = mode != GateMode::Committed;
    let stood_at = at.journal.current.clone();
    let measured = match pinned {
        Some(rev) => measure_pinned_gate(&at.journal, at.workspace, found, at.store.workflow, rev)?,
        None => measure_gate(&at.journal, at.workspace, found, at.store.workflow, mode)?,
    };
    let head = measured.commit.clone();
    let measurements = LocalMeasurements {
        gate: Some((fix.to_owned(), convert_json_shape(&measured)?)),
        ..at.measurements()
    };
    let fix = fix.to_owned();
    let gated = match mode {
        GateMode::Committed => Command::Gate {
            fix: fix.clone(),
            head,
        },
        GateMode::WorkingTree | GateMode::Staged => Command::SnapshotGate {
            fix: fix.clone(),
            head,
        },
    };
    let (journal, receipt) = at.send(measurements, "gate", gated)?;
    if receipt.outcome == ReceiptOutcome::Applied {
        return Ok((journal, true));
    }
    let reason = receipt.detail.unwrap_or_default();
    ensure!(gate_attempts(&journal, &fix) > failed_before, "{reason}");
    eprintln!("xpd: the gate did not keep {fix}. {reason}");
    if pinned.is_none()
        && mode == GateMode::Committed
        && let Some(hint) = other_commits_hint(at.workspace, at.store.workflow, &stood_at, &fix)
    {
        eprintln!("xpd: {hint}");
    }
    Ok((journal, false))
}

enum PytestFinishEval {
    Skip,
    Blocked(PytestComparison),
    Ready(PytestFinishRecord),
}

fn evaluate_pytest_finish(
    at: &RunHandle<'_>,
    here: &Path,
    pytest_capture: Option<&Path>,
    ack_workload: Option<&str>,
    reason: Option<&str>,
) -> Result<PytestFinishEval> {
    let Some(baseline) = at.journal.pytest_baseline.as_ref() else {
        ensure!(
            pytest_capture.is_none() && ack_workload.is_none() && reason.is_none(),
            "this run has no recorded baseline --pytest-capture; start a run with `--pytest-capture <BASE>` to compare workloads"
        );
        return Ok(PytestFinishEval::Skip);
    };
    let manifest_arg = pytest_capture.ok_or_else(|| {
        anyhow::anyhow!(
            "this optimize run recorded a baseline --pytest-capture; pass `--pytest-capture <AFTER>` to `xpd optimize finish`"
        )
    })?;
    let manifest_path = here.join(manifest_arg);
    let head = at.workspace.head()?;
    let mut roots: Vec<PathBuf> = at
        .journal
        .paths
        .iter()
        .map(|p| at.workspace.top.join(p))
        .collect();
    roots.push(at.workspace.top.clone());
    let after = read_pytest_capture(&manifest_path, &roots)?;
    ensure!(
        after.revision == head,
        "pytest capture revision {} does not match evaluated candidate commit {head}",
        after.revision
    );
    let changed_blobs = collect_changed_test_blobs(&at.workspace.top, &at.journal.base, &head)?;
    let comparison = compare_snapshots(baseline, &after.snapshot(), changed_blobs);
    match comparison.verdict {
        WorkloadVerdict::HardBlocked => {
            eprintln!(
                "xpd: pytest workload comparison hard-blocked finish (digest {})",
                comparison.comparison_digest
            );
            Ok(PytestFinishEval::Blocked(comparison))
        }
        WorkloadVerdict::ReviewRequired => {
            let ack = ack_workload.map_or("", str::trim);
            let why = reason.map_or("", str::trim);
            if ack != comparison.comparison_digest || why.is_empty() {
                eprintln!(
                    "xpd: pytest workload change requires review. Inspect changed files and rerun with `--ack-workload {} --reason \"...\"`",
                    comparison.comparison_digest
                );
                return Ok(PytestFinishEval::Blocked(comparison));
            }
            Ok(PytestFinishEval::Ready(PytestFinishRecord {
                verdict: WorkloadVerdict::ReviewedWorkloadChange,
                acknowledgement: Some(WorkloadAcknowledgement {
                    digest: ack.to_owned(),
                    reason: why.to_owned(),
                }),
                comparison,
            }))
        }
        WorkloadVerdict::UnchangedWorkload | WorkloadVerdict::ReviewedWorkloadChange => {
            Ok(PytestFinishEval::Ready(PytestFinishRecord {
                verdict: WorkloadVerdict::UnchangedWorkload,
                acknowledgement: None,
                comparison,
            }))
        }
    }
}

fn finish_run(
    at: RunHandle<'_>,
    here: &Path,
    pytest_capture: Option<&Path>,
    ack_workload: Option<&str>,
    reason: Option<&str>,
    found: SurveyProbe<'_>,
) -> Result<(RunJournal, bool, Option<PytestComparison>)> {
    ensure!(
        !at.journal.finished,
        "the run is finished. `xpd {} start` starts another.",
        at.store.workflow.cli_path()
    );
    if at
        .store
        .workflow
        .spec()
        .checklist
        .soft_fail_open_fix_on_finish()
        && let Some(open) = at.journal.open()
    {
        eprintln!("xpd: the fix {} is still open", open.id);
        return Ok((at.journal, false, None));
    }
    require_locked_feature_head(&at.journal, at.workspace)?;
    let pytest_finish =
        match evaluate_pytest_finish(&at, here, pytest_capture, ack_workload, reason)? {
            PytestFinishEval::Skip => None,
            PytestFinishEval::Blocked(comparison) => {
                return Ok((at.journal, false, Some(comparison)));
            }
            PytestFinishEval::Ready(record) => Some(record),
        };
    let surveyed = measure_finish(&at.journal, at.workspace, found)?;
    let comparison_preview = pytest_finish.as_ref().map(|rec| rec.comparison.clone());
    let measurements = LocalMeasurements {
        finish: Some(FinishOutput {
            checklist_requires_na: surveyed
                .checklist_after
                .iter()
                .filter(|(_, owner)| owner.requires_na)
                .map(|(id, _)| id.clone())
                .collect(),
            checklist_after: surveyed.checklist_after.keys().cloned().collect(),
            before: surveyed.before.clone(),
            after: surveyed.after.clone(),
            advice_after: surveyed.advice.clone(),
            current_lines: surveyed.current_lines,
            feature_evidence: surveyed.feature_evidence.clone(),
            model_evidence: surveyed.model_evidence.clone(),
            chart_evidence: surveyed.chart_evidence.clone(),
            pytest_finish,
        }),
        ..at.measurements()
    };
    let (journal, receipt) = at.send(measurements, "finish", Command::Finish)?;
    if receipt.outcome == ReceiptOutcome::Applied {
        report_finish(&journal, &surveyed);
        remove_if_present(&migrated_path(&at.workspace.journal))?;
        return Ok((journal, true, comparison_preview));
    }
    let unexplained = unexplained_findings(&journal, &surveyed);
    if !unexplained.is_empty() {
        report_unexplained(&surveyed, &unexplained);
        return Ok((journal, false, comparison_preview));
    }
    let unanswered = unanswered_checklist(&journal, &surveyed);
    ensure!(
        !unanswered.is_empty(),
        "{}",
        receipt.detail.unwrap_or_default()
    );
    report_unanswered(&unanswered);
    Ok((journal, false, comparison_preview))
}

/// What to try when a gate that compared several commits did not keep the fix: the gate
/// measured every commit since the run's commit, and other writers may own some of them.
fn other_commits_hint(
    workspace: &RunWorkspace,
    workflow: WorkflowId,
    stood_at: &str,
    fix: &str,
) -> Option<String> {
    let range = format!("{stood_at}..HEAD");
    let count: usize = crate::git::output(&workspace.top, &["rev-list", "--count", &range])
        .ok()?
        .trim()
        .parse()
        .ok()?;
    (count > 1).then(|| {
        format!(
            "this gate compared {count} commits since {stood_at}. When only the last one is the fix, gate it alone with `xpd {} gate {fix} --commit HEAD`",
            workflow.cli_path()
        )
    })
}

/// How many gates of the fix `id` failed.
fn gate_attempts(journal: &RunJournal, id: &str) -> usize {
    (journal.fixes())
        .find(|fix| fix.id == id)
        .map_or(0, |fix| fix.attempts.len())
}
