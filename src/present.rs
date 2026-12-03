//! `xpd present`: durable coordinator over `charts`, `tables`, `views`, and `animate`.
//!
//! Without a subcommand, `xpd present [paths]` surveys statistical charts, presentation tables,
//! multi-panel/map/network/narrative views, and `ManimGX` animation scenes in parallel, reads any
//! recorded ledger debt, and recommends which presentation tracks merit work while letting the
//! user run any subset or all four. Stateful subcommands (`start`, `select`, `advance`, `status`,
//! `resume`) store per-run coordination state in a local Duroxide SQLite instance under
//! `$XDG_STATE_HOME/xpd/present/<project-sha256>/<run>.sqlite`.

use std::collections::BTreeMap;
use std::env;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use ast_grep_language::SupportLang;
use clap::{Subcommand, ValueEnum};
use duroxide::providers::sqlite::SqliteProvider;
use duroxide::runtime::Runtime;
use duroxide::runtime::registry::{ActivityRegistry, OrchestrationRegistry};
use duroxide::{Client, OrchestrationContext, OrchestrationStatus};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::animate_workflow::{self, OpenAnimation};
use crate::ledger::durable;
use crate::ledger::gix_source::Listing;
use crate::ledger::{self, AuditSurvey, RecordedDebt, Tree, WorkflowId};
use crate::output::Format;
use crate::presentation;
use crate::syntax;

const ORCHESTRATION: &str = "xpd.present.workflow";
const ACT_SCAN: &str = "xpd.present.scan";
const DECISIONS: &str = "xpd.present.decisions";
const WAIT_TIMEOUT: Duration = Duration::from_secs(3600);

/// One data visualization or presentation workflow coordinated by `xpd present`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, ValueEnum, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Track {
    Charts,
    Tables,
    Views,
    Animate,
}

impl Track {
    /// All four presentation tracks in recommended default review order.
    pub(crate) const ALL: &'static [Self] =
        &[Self::Charts, Self::Tables, Self::Views, Self::Animate];

    /// Underlying registered ledger workflow for static presentation tracks (`None` for `animate`).
    pub(crate) const fn workflow(self) -> Option<WorkflowId> {
        match self {
            Self::Charts => Some(WorkflowId::Charts),
            Self::Tables => Some(WorkflowId::Tables),
            Self::Views => Some(WorkflowId::Views),
            Self::Animate => None,
        }
    }

    /// Short kebab-case track identifier.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Charts => "charts",
            Self::Tables => "tables",
            Self::Views => "views",
            Self::Animate => "animate",
        }
    }

    /// Top-level CLI command prefix used to run this track.
    pub(crate) const fn command(self) -> &'static str {
        match self {
            Self::Charts => "xpd charts",
            Self::Tables => "xpd tables",
            Self::Views => "xpd views",
            Self::Animate => "xpd animate",
        }
    }

    /// One-line summary of what this track covers.
    const fn purpose(self) -> &'static str {
        match self {
            Self::Charts => {
                "single-panel statistical charts, scales, distributions, color safety, and uncertainty"
            }
            Self::Tables => {
                "presentation tables, AG Grid formatting, alignment, borders, ordering, and grouping"
            }
            Self::Views => {
                "multi-panel layouts, dashboards, geospatial maps, networks, hierarchies, flows, and report narrative"
            }
            Self::Animate => "ManimGX motion explainers, previews, and final renders",
        }
    }
}

/// Top-level CLI arguments for `xpd present`.
#[derive(Debug, clap::Args)]
#[command(
    args_conflicts_with_subcommands = true,
    after_long_help = "Examples:
  xpd present
  xpd present src/ --format json
  xpd present start src/
  xpd present start src/ --workflows charts,tables
  xpd present start src/ --all"
)]
pub(crate) struct PresentArgs {
    #[command(subcommand)]
    command: Option<PresentCommand>,
    /// Files or directories to triage across charts, tables, views, and animate.
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,
    /// Output format. Default: text on a terminal, json otherwise.
    #[arg(long, value_enum)]
    format: Option<Format>,
}

/// Subcommands of `xpd present` for durable multi-track presentation coordination.
#[derive(Debug, Subcommand)]
enum PresentCommand {
    /// Start a durable present run, scan all four tracks, and recommend which ones to run.
    Start {
        /// Files or directories to survey across the presentation tracks.
        #[arg(default_value = ".")]
        paths: Vec<PathBuf>,
        /// Explicitly choose a subset of tracks (comma-separated: charts,tables,views,animate).
        #[arg(long, value_enum, value_delimiter = ',', conflicts_with = "all")]
        workflows: Vec<Track>,
        /// Select all four presentation tracks regardless of static signal counts.
        #[arg(long)]
        all: bool,
        /// Output format. Default: text on a terminal, json otherwise.
        #[arg(long, value_enum)]
        format: Option<Format>,
    },
    /// Confirm or change the selected tracks of an active present run.
    Select {
        /// The run UUID returned by `xpd present start`.
        run: Uuid,
        /// Tracks to run (comma-separated: charts,tables,views,animate).
        #[arg(long, value_enum, value_delimiter = ',', conflicts_with = "all")]
        workflows: Vec<Track>,
        /// Select all four presentation tracks.
        #[arg(long)]
        all: bool,
        /// Output format. Default: text on a terminal, json otherwise.
        #[arg(long, value_enum)]
        format: Option<Format>,
    },
    /// Record completion or skip for the active track and move to the next selected track.
    Advance {
        /// The run UUID returned by `xpd present start`.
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
    /// Show the current present stage, track recommendations, and progress.
    Status {
        /// The run UUID returned by `xpd present start`.
        run: Uuid,
        /// Output format. Default: text on a terminal, json otherwise.
        #[arg(long, value_enum)]
        format: Option<Format>,
    },
    /// Refresh track telemetry and recover an interrupted present run.
    Resume {
        /// The run UUID returned by `xpd present start`.
        run: Uuid,
        /// Output format. Default: text on a terminal, json otherwise.
        #[arg(long, value_enum)]
        format: Option<Format>,
    },
}

/// One detected `ManimGX` scene class in a scanned Python file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct DetectedScene {
    pub(crate) file: String,
    pub(crate) scene: String,
}

/// Measured signal for one presentation track.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct TrackSignal {
    pub(crate) track: Track,
    pub(crate) command: String,
    pub(crate) purpose: String,
    pub(crate) findings: usize,
    pub(crate) checklist_items: usize,
    pub(crate) by_kind: BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) scenes: Vec<DetectedScene>,
    /// Animations of this project with a preview or final render still to settle.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) open_animations: Vec<OpenAnimation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ledger_status: Option<String>,
    pub(crate) open_fixes: usize,
    pub(crate) recommended: bool,
    pub(crate) reason: String,
}

/// Output of a read-only `xpd present [paths]` triage scan.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct TriageReport {
    pub(crate) paths: Vec<String>,
    pub(crate) recommended: Vec<Track>,
    pub(crate) optional: Vec<Track>,
    pub(crate) tracks: Vec<TrackSignal>,
}

/// Progress status of one selected track inside a durable present run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TrackStatus {
    Pending,
    Active,
    Completed,
    Skipped,
}

/// One selected track tracked by the durable `xpd present` run.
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

/// Lifecycle stage of a durable `xpd present` run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PresentStage {
    Scanning,
    Selecting,
    Active,
    Complete,
    Error,
}

/// Durable state mirrored via `set_custom_status` for `xpd present`.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct PresentRun {
    run: String,
    paths: Vec<String>,
    stage: PresentStage,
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

impl PresentArgs {
    /// Runs `xpd present` triage or durable multi-track presentation coordination.
    pub(crate) fn run(self, default_format: Format) -> Result<ExitCode> {
        match self.command {
            None => {
                let format = self.format.unwrap_or(default_format);
                let root = env::current_dir()?.canonicalize()?;
                let report = scan_tracks(&root, &self.paths)?;
                print_triage(&report, format)?;
                Ok(ExitCode::SUCCESS)
            }
            Some(command) => run_workflow(command, default_format),
        }
    }
}

/// Surveys all four presentation tracks in parallel and ranks which ones have real signal.
pub(crate) fn scan_tracks(root: &Path, paths: &[PathBuf]) -> Result<TriageReport> {
    let top = ledger::git_repository(&paths[0]);
    let tree = Tree {
        top: top.as_deref(),
        shown_from: None,
    };
    let workflows: Vec<WorkflowId> = Track::ALL
        .iter()
        .filter_map(|track| track.workflow())
        .collect();
    let debt = match top.as_deref() {
        Some(repo) => ledger::recorded_ledger_debt(repo, &workflows, None)?,
        None => BTreeMap::new(),
    };
    let ledger_tracks = [Track::Charts, Track::Tables, Track::Views];
    let (surveyed_res, scenes_res) = rayon::join(
        || {
            ledger_tracks
                .par_iter()
                .map(|&track| {
                    let survey = survey_ledger_track(track, paths, tree, top.as_deref())?;
                    Ok((track, survey))
                })
                .collect::<Result<Vec<_>>>()
        },
        || scan_animate_scenes(paths, tree, top.as_deref()),
    );
    let surveyed = surveyed_res?;
    let scenes = scenes_res?;

    let mut signals = Vec::with_capacity(Track::ALL.len());
    for (track, survey) in surveyed {
        let track_debt = track.workflow().and_then(|wf| debt.get(&wf));
        signals.push(build_ledger_signal(track, &survey, track_debt));
    }
    signals.push(build_animate_signal(
        scenes,
        animate_workflow::open_animations(root)?,
    ));

    signals.sort_by(|left, right| {
        right
            .recommended
            .cmp(&left.recommended)
            .then_with(|| right.open_fixes.cmp(&left.open_fixes))
            .then_with(|| right.findings.cmp(&left.findings))
            .then_with(|| right.checklist_items.cmp(&left.checklist_items))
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

fn survey_ledger_track(
    track: Track,
    paths: &[PathBuf],
    tree: Tree<'_>,
    top: Option<&Path>,
) -> Result<AuditSurvey> {
    match track {
        Track::Charts => presentation::audit_survey(paths, tree, top, "HEAD"),
        Track::Tables => presentation::audit_tables_survey(paths, tree, top, "HEAD"),
        Track::Views => presentation::audit_views_survey(paths, tree, top, "HEAD"),
        Track::Animate => unreachable!("animate is surveyed via scan_animate_scenes"),
    }
}

fn scan_animate_scenes(
    paths: &[PathBuf],
    tree: Tree<'_>,
    top: Option<&Path>,
) -> Result<Vec<DetectedScene>> {
    let listing = Listing::of(paths, tree, top, "HEAD")?;
    let mut scenes = Vec::new();
    for (path, language) in &listing.files {
        if *language != SupportLang::Python {
            continue;
        }
        let Some(text) = listing.text(path) else {
            continue;
        };
        if !text.contains("manimgx") {
            continue;
        }
        let root = syntax::parse_as(&text, SupportLang::Python);
        let shown = tree.shown(path);
        for scene in presentation::extract_manimgx_scenes(&text, &root) {
            scenes.push(DetectedScene {
                file: shown.clone(),
                scene,
            });
        }
    }
    Ok(scenes)
}

fn build_ledger_signal(
    track: Track,
    survey: &AuditSurvey,
    debt: Option<&RecordedDebt>,
) -> TrackSignal {
    let findings = survey.findings.len();
    let checklist_items = survey.checklist_items;
    let open_fixes = debt.map_or(0, |entry| entry.open_fixes);
    let ledger_status = debt.map(|entry| entry.status.clone());
    let has_running_ledger = ledger_status.as_deref() == Some("running");
    let recommended = findings > 0 || checklist_items > 0 || open_fixes > 0 || has_running_ledger;
    let reason = if has_running_ledger {
        format!(
            "active recorded ledger ({open_fixes} open fixes, {findings} current static findings, {checklist_items} checklist items)"
        )
    } else if findings > 0 {
        format!(
            "{findings} static findings and {checklist_items} checklist items across {}",
            track.purpose()
        )
    } else if checklist_items > 0 {
        format!(
            "0 static findings; {checklist_items} checklist items for detected artifacts across {}",
            track.purpose()
        )
    } else {
        format!(
            "0 detected artifacts; optional when authoring {}",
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
        checklist_items,
        by_kind,
        scenes: Vec::new(),
        open_animations: Vec::new(),
        ledger_status,
        open_fixes,
        recommended,
        reason,
    }
}

fn build_animate_signal(scenes: Vec<DetectedScene>, open: Vec<OpenAnimation>) -> TrackSignal {
    let scene_count = scenes.len();
    let recommended = scene_count > 0 || !open.is_empty();
    let detected = if scene_count > 0 {
        let word = if scene_count == 1 { "scene" } else { "scenes" };
        let preview = scenes
            .iter()
            .take(3)
            .map(|item| format!("{}:{}", item.file, item.scene))
            .collect::<Vec<_>>()
            .join(", ");
        format!("{scene_count} ManimGX {word} detected ({preview})")
    } else {
        format!(
            "0 ManimGX scenes detected; optional when creating {}",
            Track::Animate.purpose()
        )
    };
    let reason = if open.is_empty() {
        detected
    } else {
        let word = if open.len() == 1 { "run" } else { "runs" };
        let preview = open
            .iter()
            .take(3)
            .map(|item| format!("{}:{} {}", item.file, item.scene, item.stage))
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "{} open animation {word} ({preview}); {detected}",
            open.len()
        )
    };
    TrackSignal {
        track: Track::Animate,
        command: Track::Animate.command().to_owned(),
        purpose: Track::Animate.purpose().to_owned(),
        findings: 0,
        checklist_items: scene_count,
        by_kind: BTreeMap::new(),
        scenes,
        ledger_status: (!open.is_empty()).then(|| "running".to_owned()),
        open_fixes: 0,
        open_animations: open,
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

fn compute_next_command(state: &PresentRun) -> Option<String> {
    let paths = state.paths.join(" ");
    match state.stage {
        PresentStage::Selecting => {
            if state.recommended.is_empty() {
                Some(format!("xpd present select {} --all", state.run))
            } else {
                let list = state
                    .recommended
                    .iter()
                    .map(|track| track.as_str())
                    .collect::<Vec<_>>()
                    .join(",");
                Some(format!(
                    "xpd present select {} --workflows {list}  # or --all",
                    state.run
                ))
            }
        }
        PresentStage::Active => state
            .selected
            .iter()
            .find(|item| item.status == TrackStatus::Active)
            .map(|item| match item.track {
                Track::Animate => {
                    let signal = state.signals.iter().find(|sig| sig.track == Track::Animate);
                    let open = signal.and_then(|sig| sig.open_animations.first());
                    let first_scene = signal.and_then(|sig| sig.scenes.first());
                    match (open, first_scene) {
                        (Some(animation), _) => animation.next.clone(),
                        (None, Some(scene)) => {
                            format!("xpd animate start {} {}", scene.file, scene.scene)
                        }
                        (None, None) => "xpd animate guide".to_owned(),
                    }
                }
                Track::Charts | Track::Tables | Track::Views => {
                    let has_artifacts = (state.signals.iter())
                        .find(|signal| signal.track == item.track)
                        .is_some_and(|signal| signal.findings > 0 || signal.checklist_items > 0);
                    if has_artifacts {
                        format!("{} start {paths}", item.command)
                    } else {
                        format!("{} create start <spec.json>", item.command)
                    }
                }
            }),
        PresentStage::Scanning | PresentStage::Complete | PresentStage::Error => None,
    }
}

async fn orchestrate(ctx: OrchestrationContext, start: StartInput) -> Result<PresentRun, String> {
    let mut state = PresentRun {
        run: ctx.instance_id(),
        paths: start.paths.clone(),
        stage: PresentStage::Scanning,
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
            state.stage = PresentStage::Error;
            state.error = Some(error);
            durable::publish_workflow_error(&ctx, &start.receipt, &state, state.error.as_deref())?;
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
        state.stage = PresentStage::Selecting;
    } else {
        state.selected = build_progress(&chosen, &state.signals);
        state.stage = PresentStage::Active;
    }
    state.next_command = compute_next_command(&state);

    durable::run_workflow_decision_loop(
        &ctx,
        DECISIONS,
        start.receipt,
        &mut state,
        |current| current.stage == PresentStage::Complete,
        apply_decision,
    )
    .await?;
    Ok(state)
}

async fn apply_decision(
    ctx: &OrchestrationContext,
    state: &mut PresentRun,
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
            state.stage = PresentStage::Active;
            state.error = None;
        }
        Decision::Advance { track, skip, note } => {
            ensure!(
                state.stage == PresentStage::Active,
                "cannot advance before selecting tracks with `xpd present select`"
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
            refresh_signals(ctx, state).await?;
            let settled = &state.selected[target_idx];
            ensure!(
                skip || settled.ledger_status.as_deref() != Some("running"),
                "the recorded `{}` ledger is still running; finish it with `{} finish`, or pass --skip with --note",
                settled.track.as_str(),
                settled.command
            );
            state.selected[target_idx].status = if skip {
                TrackStatus::Skipped
            } else {
                TrackStatus::Completed
            };
            if note.is_some() {
                state.selected[target_idx].note = note;
            }
            if let Some(next_idx) = state
                .selected
                .iter()
                .position(|item| item.status == TrackStatus::Pending)
            {
                state.selected[next_idx].status = TrackStatus::Active;
                state.stage = PresentStage::Active;
            } else if state
                .selected
                .iter()
                .all(|item| matches!(item.status, TrackStatus::Completed | TrackStatus::Skipped))
            {
                state.stage = PresentStage::Complete;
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

async fn refresh_signals(ctx: &OrchestrationContext, state: &mut PresentRun) -> Result<()> {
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

fn run_workflow(command: PresentCommand, default_format: Format) -> Result<ExitCode> {
    let root = env::current_dir()?.canonicalize()?;
    let format = match &command {
        PresentCommand::Start { format, .. }
        | PresentCommand::Select { format, .. }
        | PresentCommand::Advance { format, .. }
        | PresentCommand::Status { format, .. }
        | PresentCommand::Resume { format, .. } => format.unwrap_or(default_format),
    };
    let observing = matches!(command, PresentCommand::Status { .. });
    let run_id = match &command {
        PresentCommand::Start { .. } => Uuid::new_v4(),
        PresentCommand::Select { run, .. }
        | PresentCommand::Advance { run, .. }
        | PresentCommand::Status { run, .. }
        | PresentCommand::Resume { run, .. } => *run,
    }
    .simple()
    .to_string();

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("cannot build the Tokio runtime for present")?;
    let state = runtime.block_on(execute(command, root, &run_id))?;
    print_run(&state, format)?;
    if observing {
        return Ok(ExitCode::SUCCESS);
    }
    Ok(match state.stage {
        PresentStage::Error => ExitCode::from(2),
        _ => ExitCode::SUCCESS,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StoreMode {
    Create,
    Existing,
}

async fn execute(command: PresentCommand, root: PathBuf, run_id: &str) -> Result<PresentRun> {
    let mode = if matches!(command, PresentCommand::Start { .. }) {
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

    if matches!(command, PresentCommand::Status { .. }) {
        return read_state(client.get_orchestration_status(run_id).await?)?
            .with_context(|| format!("present run {run_id} has no saved state"));
    }

    let worker = start_worker(Arc::clone(&provider), Arc::from(root.as_path())).await;
    let receipt = Uuid::new_v4().simple().to_string();
    let result = async {
        match command {
            PresentCommand::Start {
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
            PresentCommand::Select { workflows, all, .. } => {
                let tracks = if all { Track::ALL.to_vec() } else { workflows };
                enqueue(&client, run_id, &receipt, Decision::Select { tracks }).await?;
            }
            PresentCommand::Advance {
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
            PresentCommand::Resume { .. } => {
                enqueue(&client, run_id, &receipt, Decision::Resume).await?;
            }
            PresentCommand::Status { .. } => unreachable!(),
        }
        wait_for_receipt(&client, run_id, &receipt).await
    }
    .await;
    worker.shutdown(None).await;
    result
}

async fn enqueue(client: &Client, run_id: &str, receipt: &str, decision: Decision) -> Result<()> {
    durable::enqueue_workflow_decision(client, run_id, DECISIONS, receipt, decision, "present")
        .await
}

async fn wait_for_receipt(client: &Client, run_id: &str, receipt: &str) -> Result<PresentRun> {
    durable::wait_for_workflow_receipt(
        client,
        run_id,
        receipt,
        WAIT_TIMEOUT,
        "present",
        "present run",
    )
    .await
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

fn read_state(status: OrchestrationStatus) -> Result<Option<PresentRun>> {
    durable::read_workflow_state(status, "present")
}

fn store_path(root: &Path, run: &str, mode: StoreMode) -> Result<PathBuf> {
    let store_mode = match mode {
        StoreMode::Create => durable::LocalStoreMode::Create,
        StoreMode::Existing => durable::LocalStoreMode::Existing,
    };
    durable::local_run_store_path(
        root,
        "xpd/present",
        run,
        store_mode,
        "present",
        "present run",
    )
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
            let _ = writeln!(out, "xpd present: recommended tracks: {rec_names}");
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
                    "Start all tracks manually with: xpd present start {joined_paths} --all"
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
                    "Start recommended: xpd present start {joined_paths} --workflows {list}"
                );
                let _ = writeln!(
                    out,
                    "Or start all four: xpd present start {joined_paths} --all"
                );
            }
            print!("{out}");
        }
    }
    Ok(())
}

fn print_run(state: &PresentRun, format: Format) -> Result<()> {
    match format {
        Format::Json => {
            println!("{}", serde_json::to_string(state)?);
        }
        Format::Text => {
            let label = match state.stage {
                PresentStage::Scanning => "scanning",
                PresentStage::Selecting => "awaiting track selection",
                PresentStage::Active => "active",
                PresentStage::Complete => "complete",
                PresentStage::Error => "error",
            };
            println!("Present {} ({label})", state.run);
            if state.selected.is_empty() {
                for signal in &state.signals {
                    let tag = if signal.recommended {
                        "recommended"
                    } else {
                        "optional"
                    };
                    println!(
                        "  [{tag}] {:<8} {} findings, {} items ({})",
                        signal.track.as_str(),
                        signal.findings,
                        signal.checklist_items,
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
