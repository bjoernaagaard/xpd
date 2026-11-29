//! `xpd enhance`: durable coordinator over `harden`, `discover`, `untangle`, and `optimize`.
//!
//! Without a subcommand, `xpd enhance [paths]` surveys all four improvement workflows in parallel,
//! reads any existing recorded ledger debt, and recommends which tracks merit work while letting
//! the user run any subset or all four. The stateful subcommands (`start`, `select`, `advance`,
//! `status`, `resume`) store per-run coordination state in a local Duroxide SQLite instance under
//! `$XDG_STATE_HOME/xpd/enhance/<project-sha256>/<run>.sqlite`.

use std::collections::BTreeMap;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use clap::{Subcommand, ValueEnum};
use duroxide::providers::sqlite::SqliteProvider;
use duroxide::runtime::Runtime;
use duroxide::runtime::registry::{ActivityRegistry, OrchestrationRegistry};
use duroxide::{Client, OrchestrationContext, OrchestrationStatus};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::ledger::{self, AuditSurvey, RecordedDebt, Tree, WorkflowId};
use crate::output::Format;

const ORCHESTRATION: &str = "xpd.enhance.workflow";
const ACT_SCAN: &str = "xpd.enhance.scan";
const DECISIONS: &str = "xpd.enhance.decisions";
const WAIT_TIMEOUT: Duration = Duration::from_secs(3600);

/// One improvement workflow coordinated by `xpd enhance`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, ValueEnum, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Track {
    Harden,
    Discover,
    Untangle,
    Optimize,
}

impl Track {
    /// All four enhancement tracks in recommended default review order.
    pub(crate) const ALL: &'static [Self] =
        &[Self::Harden, Self::Discover, Self::Untangle, Self::Optimize];

    /// Underlying registered ledger workflow for this track.
    pub(crate) const fn workflow(self) -> WorkflowId {
        match self {
            Self::Harden => WorkflowId::Harden,
            Self::Discover => WorkflowId::Discover,
            Self::Untangle => WorkflowId::Untangle,
            Self::Optimize => WorkflowId::Optimize,
        }
    }

    /// Short kebab-case track identifier.
    pub(crate) const fn as_str(self) -> &'static str {
        self.workflow().as_str()
    }

    /// CLI command prefix used to run this track's own ledger.
    pub(crate) const fn command(self) -> &'static str {
        match self {
            Self::Harden => "xpd enhance harden",
            Self::Discover => "xpd enhance discover",
            Self::Untangle => "xpd enhance untangle",
            Self::Optimize => "xpd optimize",
        }
    }

    /// One-line summary of what this track improves.
    const fn purpose(self) -> &'static str {
        match self {
            Self::Harden => "silent failures, fixed waits, determinism, and test reliability",
            Self::Discover => "plain-text searchability, naming collisions, and vague modules",
            Self::Untangle => "coupling, copies, dead modules, and structural simplification",
            Self::Optimize => "CPU, memory, and I/O waste with honest-performance measurements",
        }
    }
}

/// Top-level CLI arguments for `xpd enhance`.
#[derive(Debug, clap::Args)]
#[command(
    args_conflicts_with_subcommands = true,
    after_long_help = "Examples:
  xpd enhance
  xpd enhance src/ --format json
  xpd enhance start src/
  xpd enhance start src/ --workflows harden,discover
  xpd enhance start src/ --all
  xpd enhance harden src/
  xpd enhance discover src/
  xpd enhance untangle --map src/"
)]
pub(crate) struct EnhanceArgs {
    #[command(subcommand)]
    command: Option<EnhanceCommand>,
    /// Files or directories to triage across harden, discover, untangle, and optimize.
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,
    /// Output format. Default: text on a terminal, json otherwise.
    #[arg(long, value_enum)]
    format: Option<Format>,
}

/// Subcommands of `xpd enhance`: durable coordination plus the folded improvement workflows.
#[derive(Debug, Subcommand)]
enum EnhanceCommand {
    /// Start a durable enhance run, scan all four tracks, and recommend which ones to run.
    Start {
        /// Files or directories to survey across the enhancement tracks.
        #[arg(default_value = ".")]
        paths: Vec<PathBuf>,
        /// Explicitly choose a subset of tracks (comma-separated: harden,discover,untangle,optimize).
        #[arg(long, value_enum, value_delimiter = ',', conflicts_with = "all")]
        workflows: Vec<Track>,
        /// Select all four enhancement tracks regardless of static finding counts.
        #[arg(long)]
        all: bool,
        /// Output format. Default: text on a terminal, json otherwise.
        #[arg(long, value_enum)]
        format: Option<Format>,
    },
    /// Confirm or change the selected tracks of an active enhance run.
    Select {
        /// The run UUID returned by `xpd enhance start`.
        run: Uuid,
        /// Tracks to run (comma-separated: harden,discover,untangle,optimize).
        #[arg(long, value_enum, value_delimiter = ',', conflicts_with = "all")]
        workflows: Vec<Track>,
        /// Select all four enhancement tracks.
        #[arg(long)]
        all: bool,
        /// Output format. Default: text on a terminal, json otherwise.
        #[arg(long, value_enum)]
        format: Option<Format>,
    },
    /// Record completion or skip for the active track and move to the next selected track.
    Advance {
        /// The run UUID returned by `xpd enhance start`.
        run: Uuid,
        /// Specific track to settle instead of the currently active track.
        #[arg(long, value_enum)]
        track: Option<Track>,
        /// Mark the track skipped instead of completed.
        #[arg(long)]
        skip: bool,
        /// Short summary note recorded on the track.
        #[arg(long)]
        note: Option<String>,
        /// Output format. Default: text on a terminal, json otherwise.
        #[arg(long, value_enum)]
        format: Option<Format>,
    },
    /// Show the current enhance stage, track recommendations, and progress.
    Status {
        /// The run UUID returned by `xpd enhance start`.
        run: Uuid,
        /// Output format. Default: text on a terminal, json otherwise.
        #[arg(long, value_enum)]
        format: Option<Format>,
    },
    /// Refresh track telemetry and recover an interrupted enhance run.
    Resume {
        /// The run UUID returned by `xpd enhance start`.
        run: Uuid,
        /// Output format. Default: text on a terminal, json otherwise.
        #[arg(long, value_enum)]
        format: Option<Format>,
    },
    /// Refactor codebase structure, coupling, copies, and dead weight in a recorded ledger.
    Untangle(crate::untangle::UntangleArgs),
    /// Find and fix silent failures, fixed waits, and flaky tests in a recorded ledger.
    Harden(crate::harden::HardenArgs),
    /// Improve plain-text searchability, naming, and module focus in a recorded ledger.
    Discover(crate::discover::DiscoverArgs),
}

/// Measured signal for one enhancement track.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct TrackSignal {
    pub(crate) track: Track,
    pub(crate) command: String,
    pub(crate) purpose: String,
    pub(crate) findings: usize,
    pub(crate) checklist_items: usize,
    pub(crate) by_kind: BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ledger_status: Option<String>,
    pub(crate) open_fixes: usize,
    pub(crate) recommended: bool,
    pub(crate) reason: String,
}

/// Output of a read-only `xpd enhance [paths]` triage scan.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct TriageReport {
    pub(crate) paths: Vec<String>,
    pub(crate) recommended: Vec<Track>,
    pub(crate) optional: Vec<Track>,
    pub(crate) tracks: Vec<TrackSignal>,
}

/// Progress status of one selected track inside a durable enhance run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TrackStatus {
    Pending,
    Active,
    Completed,
    Skipped,
}

/// One selected track tracked by the durable `xpd enhance` run.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct TrackProgress {
    track: Track,
    command: String,
    status: TrackStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ledger_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

/// Lifecycle stage of a durable `xpd enhance` run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum EnhanceStage {
    Scanning,
    Selecting,
    Active,
    Complete,
    Error,
}

/// Durable state mirrored via `set_custom_status` for `xpd enhance`.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct EnhanceRun {
    run: String,
    paths: Vec<String>,
    stage: EnhanceStage,
    recommended: Vec<Track>,
    signals: Vec<TrackSignal>,
    selected: Vec<TrackProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    next_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StartInput {
    paths: Vec<String>,
    explicit_tracks: Vec<Track>,
    select_all: bool,
    receipt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
enum Decision {
    Select {
        tracks: Vec<Track>,
    },
    Advance {
        track: Option<Track>,
        skip: bool,
        note: Option<String>,
    },
    Resume,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Request {
    receipt: String,
    decision: Decision,
}

impl EnhanceArgs {
    /// Runs `xpd enhance` triage, durable coordination, or a folded track workflow.
    pub(crate) fn run(self, default_format: Format) -> Result<ExitCode> {
        match self.command {
            None => {
                let format = self.format.unwrap_or(default_format);
                let root = env::current_dir()?.canonicalize()?;
                let report = scan_tracks(&root, &self.paths)?;
                print_triage(&report, format)?;
                Ok(ExitCode::SUCCESS)
            }
            Some(EnhanceCommand::Untangle(args)) => args.run(default_format),
            Some(EnhanceCommand::Harden(args)) => args.run(default_format),
            Some(EnhanceCommand::Discover(args)) => args.run(default_format),
            Some(command) => run_workflow(command, default_format),
        }
    }
}

/// Surveys all four enhancement tracks in parallel and ranks which ones have real signal.
pub(crate) fn scan_tracks(root: &Path, paths: &[PathBuf]) -> Result<TriageReport> {
    let top = ledger::git_repository(&paths[0]);
    let tree = Tree {
        top: top.as_deref(),
        shown_from: None,
    };
    let workflows: Vec<WorkflowId> = Track::ALL.iter().map(|track| track.workflow()).collect();
    let debt = match top.as_deref() {
        Some(repo) => ledger::recorded_ledger_debt(repo, &workflows)?,
        None => BTreeMap::new(),
    };
    let surveyed: Vec<(Track, AuditSurvey)> = Track::ALL
        .par_iter()
        .map(|&track| {
            let survey = survey_track(track, paths, tree, top.as_deref())?;
            Ok((track, survey))
        })
        .collect::<Result<Vec<_>>>()?;

    let mut signals = Vec::with_capacity(surveyed.len());
    for (track, survey) in surveyed {
        signals.push(build_signal(track, &survey, debt.get(&track.workflow())));
    }
    signals.sort_by(|left, right| {
        right
            .recommended
            .cmp(&left.recommended)
            .then_with(|| right.open_fixes.cmp(&left.open_fixes))
            .then_with(|| right.findings.cmp(&left.findings))
            .then_with(|| left.track.cmp(&right.track))
    });

    let recommended: Vec<Track> = signals
        .iter()
        .filter(|signal| signal.recommended)
        .map(|signal| signal.track)
        .collect();
    let optional: Vec<Track> = signals
        .iter()
        .filter(|signal| !signal.recommended)
        .map(|signal| signal.track)
        .collect();
    let shown_paths = paths
        .iter()
        .map(|path| {
            path.strip_prefix(root)
                .unwrap_or(path)
                .display()
                .to_string()
        })
        .collect();
    Ok(TriageReport {
        paths: shown_paths,
        recommended,
        optional,
        tracks: signals,
    })
}

fn survey_track(
    track: Track,
    paths: &[PathBuf],
    tree: Tree<'_>,
    top: Option<&Path>,
) -> Result<AuditSurvey> {
    match track {
        Track::Harden => crate::harden::audit_survey(paths, tree, top, "HEAD"),
        Track::Discover => crate::discover::audit_survey(paths, tree, top, "HEAD"),
        Track::Untangle => crate::untangle::audit_survey(paths, tree, top, "HEAD"),
        Track::Optimize => crate::optimize::audit_survey(paths, tree, top, "HEAD"),
    }
}

fn build_signal(track: Track, survey: &AuditSurvey, debt: Option<&RecordedDebt>) -> TrackSignal {
    let findings = survey.findings.len();
    let open_fixes = debt.map_or(0, |entry| entry.open_fixes);
    let ledger_status = debt.map(|entry| entry.status.clone());
    let has_running_ledger = ledger_status.as_deref() == Some("running");
    let recommended = findings > 0 || open_fixes > 0 || has_running_ledger;
    let reason = if has_running_ledger {
        format!(
            "active recorded ledger ({open_fixes} open fixes, {findings} current static findings)"
        )
    } else if findings > 0 {
        format!("{findings} static findings across {}", track.purpose())
    } else {
        format!(
            "0 static findings; optional for manual checklist review of {}",
            track.purpose()
        )
    };
    let mut by_kind = BTreeMap::new();
    for finding in &survey.findings {
        *by_kind.entry(finding.kind.clone()).or_insert(0) += 1;
    }
    TrackSignal {
        track,
        command: track.command().to_owned(),
        purpose: track.purpose().to_owned(),
        findings,
        checklist_items: survey.checklist_items,
        by_kind,
        ledger_status,
        open_fixes,
        recommended,
        reason,
    }
}

fn dedup_tracks(tracks: &[Track]) -> Vec<Track> {
    let mut out = Vec::new();
    for &track in tracks {
        if !out.contains(&track) {
            out.push(track);
        }
    }
    out
}

fn build_progress(tracks: &[Track], signals: &[TrackSignal]) -> Vec<TrackProgress> {
    let by_track: BTreeMap<Track, &TrackSignal> = signals
        .iter()
        .map(|signal| (signal.track, signal))
        .collect();
    tracks
        .iter()
        .enumerate()
        .map(|(index, &track)| TrackProgress {
            track,
            command: track.command().to_owned(),
            status: if index == 0 {
                TrackStatus::Active
            } else {
                TrackStatus::Pending
            },
            ledger_status: by_track
                .get(&track)
                .and_then(|signal| signal.ledger_status.clone()),
            note: None,
        })
        .collect()
}

fn compute_next_command(state: &EnhanceRun) -> Option<String> {
    let paths = state.paths.join(" ");
    match state.stage {
        EnhanceStage::Selecting => {
            if state.recommended.is_empty() {
                Some(format!("xpd enhance select {} --all", state.run))
            } else {
                let list = state
                    .recommended
                    .iter()
                    .map(|track| track.as_str())
                    .collect::<Vec<_>>()
                    .join(",");
                Some(format!(
                    "xpd enhance select {} --workflows {list}  # or --all",
                    state.run
                ))
            }
        }
        EnhanceStage::Active => state
            .selected
            .iter()
            .find(|item| item.status == TrackStatus::Active)
            .map(|item| format!("{} start {paths} --check \"<check-cmd>\"", item.command)),
        EnhanceStage::Scanning | EnhanceStage::Complete | EnhanceStage::Error => None,
    }
}

async fn orchestrate(ctx: OrchestrationContext, start: StartInput) -> Result<EnhanceRun, String> {
    let mut state = EnhanceRun {
        run: ctx.instance_id(),
        paths: start.paths.clone(),
        stage: EnhanceStage::Scanning,
        recommended: Vec::new(),
        signals: Vec::new(),
        selected: Vec::new(),
        next_command: None,
        error: None,
    };
    ctx.set_custom_status(serde_json::to_string(&state).map_err(|err| err.to_string())?);

    let report: TriageReport = match ctx
        .schedule_activity_typed::<_, TriageReport>(ACT_SCAN, &start.paths)
        .await
    {
        Ok(report) => report,
        Err(error) => {
            state.stage = EnhanceStage::Error;
            state.error = Some(error);
            ctx.set_custom_status(serde_json::to_string(&state).map_err(|err| err.to_string())?);
            ctx.set_kv_value_typed(&start.receipt, &state.error);
            return Ok(state);
        }
    };

    state.recommended = report.recommended;
    state.signals = report.tracks;
    let chosen = if start.select_all {
        Track::ALL.to_vec()
    } else if !start.explicit_tracks.is_empty() {
        dedup_tracks(&start.explicit_tracks)
    } else {
        Vec::new()
    };

    if chosen.is_empty() {
        state.stage = EnhanceStage::Selecting;
    } else {
        state.selected = build_progress(&chosen, &state.signals);
        state.stage = EnhanceStage::Active;
    }
    state.next_command = compute_next_command(&state);

    let mut receipt = start.receipt;
    let mut rejection = None::<String>;
    loop {
        ctx.set_custom_status(serde_json::to_string(&state).map_err(|err| err.to_string())?);
        ctx.set_kv_value_typed(&receipt, &rejection);
        if state.stage == EnhanceStage::Complete {
            return Ok(state);
        }
        let raw = ctx.dequeue_event(DECISIONS).await;
        let request: Request = serde_json::from_str(&raw).map_err(|err| err.to_string())?;
        ctx.clear_kv_value(receipt);
        receipt = request.receipt;
        rejection = apply_decision(&ctx, &mut state, request.decision)
            .await
            .err()
            .map(|err| err.to_string());
    }
}

async fn apply_decision(
    ctx: &OrchestrationContext,
    state: &mut EnhanceRun,
    decision: Decision,
) -> Result<()> {
    match decision {
        Decision::Select { tracks } => {
            let chosen = dedup_tracks(&tracks);
            ensure!(
                !chosen.is_empty(),
                "select at least one track or pass --all"
            );
            state.selected = build_progress(&chosen, &state.signals);
            state.stage = EnhanceStage::Active;
            state.error = None;
        }
        Decision::Advance { track, skip, note } => {
            ensure!(
                state.stage == EnhanceStage::Active,
                "cannot advance before selecting tracks with `xpd enhance select`"
            );
            let target_idx = match track {
                Some(wanted) => state
                    .selected
                    .iter()
                    .position(|item| item.track == wanted)
                    .with_context(|| {
                        format!("track `{}` is not selected in this run", wanted.as_str())
                    })?,
                None => state
                    .selected
                    .iter()
                    .position(|item| item.status == TrackStatus::Active)
                    .context("no active track left to advance")?,
            };
            state.selected[target_idx].status = if skip {
                TrackStatus::Skipped
            } else {
                TrackStatus::Completed
            };
            if note.is_some() {
                state.selected[target_idx].note = note;
            }
            refresh_signals(ctx, state).await?;
            if let Some(next_idx) = state
                .selected
                .iter()
                .position(|item| item.status == TrackStatus::Pending)
            {
                state.selected[next_idx].status = TrackStatus::Active;
                state.stage = EnhanceStage::Active;
            } else if state
                .selected
                .iter()
                .all(|item| matches!(item.status, TrackStatus::Completed | TrackStatus::Skipped))
            {
                state.stage = EnhanceStage::Complete;
            }
        }
        Decision::Resume => {
            refresh_signals(ctx, state).await?;
            state.error = None;
        }
    }
    state.next_command = compute_next_command(state);
    Ok(())
}

async fn refresh_signals(ctx: &OrchestrationContext, state: &mut EnhanceRun) -> Result<()> {
    let report: TriageReport = ctx
        .schedule_activity_typed::<_, TriageReport>(ACT_SCAN, &state.paths)
        .await
        .map_err(anyhow::Error::msg)?;
    state.recommended = report.recommended;
    state.signals = report.tracks;
    let statuses: BTreeMap<Track, Option<String>> = state
        .signals
        .iter()
        .map(|signal| (signal.track, signal.ledger_status.clone()))
        .collect();
    for item in &mut state.selected {
        if let Some(status) = statuses.get(&item.track) {
            item.ledger_status.clone_from(status);
        }
    }
    Ok(())
}

fn run_workflow(command: EnhanceCommand, default_format: Format) -> Result<ExitCode> {
    let root = env::current_dir()?.canonicalize()?;
    let format = match &command {
        EnhanceCommand::Start { format, .. }
        | EnhanceCommand::Select { format, .. }
        | EnhanceCommand::Advance { format, .. }
        | EnhanceCommand::Status { format, .. }
        | EnhanceCommand::Resume { format, .. } => format.unwrap_or(default_format),
        EnhanceCommand::Untangle(_) | EnhanceCommand::Harden(_) | EnhanceCommand::Discover(_) => {
            unreachable!("folded track commands return before run_workflow")
        }
    };
    let observing = matches!(command, EnhanceCommand::Status { .. });
    let run_id = match &command {
        EnhanceCommand::Start { .. } => Uuid::new_v4(),
        EnhanceCommand::Select { run, .. }
        | EnhanceCommand::Advance { run, .. }
        | EnhanceCommand::Status { run, .. }
        | EnhanceCommand::Resume { run, .. } => *run,
        EnhanceCommand::Untangle(_) | EnhanceCommand::Harden(_) | EnhanceCommand::Discover(_) => {
            unreachable!("folded track commands return before run_workflow")
        }
    }
    .simple()
    .to_string();

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("cannot build the Tokio runtime for enhance")?;
    let state = runtime.block_on(execute(command, root, &run_id))?;
    print_run(&state, format)?;
    if observing {
        return Ok(ExitCode::SUCCESS);
    }
    Ok(match state.stage {
        EnhanceStage::Error => ExitCode::from(2),
        _ => ExitCode::SUCCESS,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StoreMode {
    Create,
    Existing,
}

async fn execute(command: EnhanceCommand, root: PathBuf, run_id: &str) -> Result<EnhanceRun> {
    let mode = if matches!(command, EnhanceCommand::Start { .. }) {
        StoreMode::Create
    } else {
        StoreMode::Existing
    };
    let db = store_path(&root, run_id, mode)?;
    let sqlite_mode = match mode {
        StoreMode::Create => "rwc",
        StoreMode::Existing => "rw",
    };
    let url = format!("sqlite:{}?mode={sqlite_mode}", db.display());
    let provider = Arc::new(SqliteProvider::new(&url, None).await?);
    let client = Client::new(Arc::<SqliteProvider>::clone(&provider));

    if matches!(command, EnhanceCommand::Status { .. }) {
        return read_state(client.get_orchestration_status(run_id).await?)?
            .with_context(|| format!("enhance run {run_id} has no saved state"));
    }

    let worker = start_worker(Arc::clone(&provider), Arc::from(root.as_path())).await;
    let receipt = Uuid::new_v4().simple().to_string();
    let result = async {
        match command {
            EnhanceCommand::Start {
                paths,
                workflows,
                all,
                ..
            } => {
                let shown: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
                client
                    .start_orchestration_typed(
                        run_id,
                        ORCHESTRATION,
                        &StartInput {
                            paths: shown,
                            explicit_tracks: workflows,
                            select_all: all,
                            receipt: receipt.clone(),
                        },
                    )
                    .await?;
            }
            EnhanceCommand::Select { workflows, all, .. } => {
                let tracks = if all { Track::ALL.to_vec() } else { workflows };
                enqueue(&client, run_id, &receipt, Decision::Select { tracks }).await?;
            }
            EnhanceCommand::Advance {
                track, skip, note, ..
            } => {
                enqueue(
                    &client,
                    run_id,
                    &receipt,
                    Decision::Advance { track, skip, note },
                )
                .await?;
            }
            EnhanceCommand::Resume { .. } => {
                enqueue(&client, run_id, &receipt, Decision::Resume).await?;
            }
            EnhanceCommand::Status { .. }
            | EnhanceCommand::Untangle(_)
            | EnhanceCommand::Harden(_)
            | EnhanceCommand::Discover(_) => unreachable!(),
        }
        wait_for_receipt(&client, run_id, &receipt).await
    }
    .await;
    worker.shutdown(None).await;
    result
}

async fn enqueue(client: &Client, run_id: &str, receipt: &str, decision: Decision) -> Result<()> {
    let payload = serde_json::to_string(&Request {
        receipt: receipt.to_owned(),
        decision,
    })?;
    client
        .enqueue_event(run_id, DECISIONS, payload)
        .await
        .context("cannot send decision to enhance run")
}

async fn wait_for_receipt(client: &Client, run_id: &str, receipt: &str) -> Result<EnhanceRun> {
    tokio::select! {
        biased;
        reply = client.wait_for_kv_value_typed::<Option<String>>(run_id, receipt, WAIT_TIMEOUT) => {
            if let Some(rejected) = reply? {
                bail!("{rejected}");
            }
            read_state(client.get_orchestration_status(run_id).await?)?
                .context("missing enhance state after receipt")
        }
        done = client.wait_for_orchestration(run_id, WAIT_TIMEOUT) => {
            read_state(done?)?.context("missing completed enhance run")
        }
    }
}

async fn start_worker(provider: Arc<SqliteProvider>, root: Arc<Path>) -> Arc<Runtime> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()),
        )
        .with_writer(std::io::stderr)
        .try_init();
    let scan_root = Arc::clone(&root);
    let activities = ActivityRegistry::builder()
        .register_typed(ACT_SCAN, move |_, paths: Vec<String>| {
            let root = Arc::clone(&scan_root);
            async move {
                let pathbufs: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
                tokio::task::spawn_blocking(move || scan_tracks(&root, &pathbufs))
                    .await
                    .map_err(|err| err.to_string())?
                    .map_err(|err| err.to_string())
            }
        })
        .build();
    let orchestrations = OrchestrationRegistry::builder()
        .register_typed(ORCHESTRATION, orchestrate)
        .build();
    Runtime::start_with_store(provider, activities, orchestrations).await
}

fn read_state(status: OrchestrationStatus) -> Result<Option<EnhanceRun>> {
    match status {
        OrchestrationStatus::Failed { details, .. } => {
            bail!("enhance workflow failed: {details:?}")
        }
        OrchestrationStatus::Completed { output, .. }
        | OrchestrationStatus::Running {
            custom_status: Some(output),
            ..
        } => Ok(Some(serde_json::from_str(&output)?)),
        _ => Ok(None),
    }
}

fn store_path(root: &Path, run: &str, mode: StoreMode) -> Result<PathBuf> {
    let state = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| env::home_dir().map(|path| path.join(".local/state")))
        .context("cannot find the user state directory for enhance runs")?;
    let namespace = Sha256::digest(root.as_os_str().as_encoded_bytes());
    let runs = state.join("xpd/enhance").join(format!("{namespace:x}"));
    if mode == StoreMode::Create {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.recursive(true).create(&runs)?;
    }
    let path = runs.join(format!("{run}.sqlite"));
    ensure!(
        !path.is_symlink(),
        "invalid enhance database {}",
        path.display()
    );
    ensure!(
        mode == StoreMode::Create || path.is_file(),
        "unknown enhance run {run}"
    );
    Ok(path)
}

fn print_triage(report: &TriageReport, format: Format) -> Result<()> {
    match format {
        Format::Json => {
            println!("{}", serde_json::to_string(report)?);
        }
        Format::Text => {
            let mut out = String::new();
            let rec_names = if report.recommended.is_empty() {
                "none".to_owned()
            } else {
                report
                    .recommended
                    .iter()
                    .map(|track| track.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let _ = writeln!(out, "xpd enhance: recommended tracks: {rec_names}");
            for signal in &report.tracks {
                let tag = if signal.recommended {
                    "RECOMMENDED"
                } else {
                    "optional"
                };
                let _ = writeln!(
                    out,
                    "  [{tag}] {:<8} ({}) — {}",
                    signal.track.as_str(),
                    signal.command,
                    signal.reason
                );
            }
            let joined_paths = report.paths.join(" ");
            if report.recommended.is_empty() {
                let _ = writeln!(
                    out,
                    "Start all tracks manually with: xpd enhance start {joined_paths} --all"
                );
            } else {
                let list = report
                    .recommended
                    .iter()
                    .map(|track| track.as_str())
                    .collect::<Vec<_>>()
                    .join(",");
                let _ = writeln!(
                    out,
                    "Start recommended: xpd enhance start {joined_paths} --workflows {list}"
                );
                let _ = writeln!(
                    out,
                    "Or start all four: xpd enhance start {joined_paths} --all"
                );
            }
            print!("{out}");
        }
    }
    Ok(())
}

fn print_run(state: &EnhanceRun, format: Format) -> Result<()> {
    match format {
        Format::Json => {
            println!("{}", serde_json::to_string(state)?);
        }
        Format::Text => {
            let label = match state.stage {
                EnhanceStage::Scanning => "scanning",
                EnhanceStage::Selecting => "awaiting track selection",
                EnhanceStage::Active => "active",
                EnhanceStage::Complete => "complete",
                EnhanceStage::Error => "error",
            };
            println!("Enhance {} ({label})", state.run);
            if state.selected.is_empty() {
                for signal in &state.signals {
                    let tag = if signal.recommended {
                        "recommended"
                    } else {
                        "optional"
                    };
                    println!(
                        "  [{tag}] {:<8} {} findings ({})",
                        signal.track.as_str(),
                        signal.findings,
                        signal.command
                    );
                }
            } else {
                for item in &state.selected {
                    let mark = match item.status {
                        TrackStatus::Pending => "pending",
                        TrackStatus::Active => "ACTIVE",
                        TrackStatus::Completed => "done",
                        TrackStatus::Skipped => "skipped",
                    };
                    let ledger = item
                        .ledger_status
                        .as_deref()
                        .map_or(String::new(), |status| format!(" [ledger: {status}]"));
                    let note = item
                        .note
                        .as_deref()
                        .map_or(String::new(), |text| format!(" — {text}"));
                    println!(
                        "  [{mark}] {:<8} ({}){ledger}{note}",
                        item.track.as_str(),
                        item.command
                    );
                }
            }
            if let Some(next) = &state.next_command {
                println!("Next: {next}");
            }
            if let Some(error) = &state.error {
                println!("Error: {error}");
            }
        }
    }
    Ok(())
}
