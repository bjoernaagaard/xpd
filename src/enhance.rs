//! `xpd enhance`: durable coordinator over `untangle`, `harden`, `discover`, and `optimize`.
//!
//! Without a subcommand, `xpd enhance [paths]` surveys all four improvement workflows in parallel,
//! reads any existing recorded ledger debt, and recommends which tracks merit work while letting
//! the user run any subset or all four. The stateful subcommands (`start`, `select`, `advance`,
//! `status`, `resume`) store per-run coordination state in a local Duroxide SQLite instance under
//! `$XDG_STATE_HOME/xpd/enhance/<project-sha256>/<run>.sqlite`.

use std::collections::{BTreeMap, HashSet};
use std::env;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use clap::{Subcommand, ValueEnum};
use duroxide::providers::sqlite::SqliteProvider;
use duroxide::runtime::Runtime;
use duroxide::runtime::registry::{ActivityRegistry, OrchestrationRegistry};
use duroxide::{Client, OrchestrationContext, OrchestrationStatus};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::catalog::LocalRuleLanguages;
use crate::ledger::durable;
use crate::ledger::survey_snapshot::SurveySnapshot;
use crate::ledger::{self, AuditSurvey, RecordedDebt, Tree, WorkflowId};
use crate::output::Format;
use crate::pack;
use crate::syntax;
use crate::workspace::Workspace;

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
    Untangle,
    Harden,
    Discover,
    Optimize,
}

impl Track {
    /// All four enhancement tracks in recommended default review order.
    pub(crate) const ALL: &'static [Self] =
        &[Self::Untangle, Self::Harden, Self::Discover, Self::Optimize];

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
  xpd enhance untangle --map src/

Rule interactions:
  Change                                 Can trigger
  copy, near-copy, look-alike            volatile-import, constant-parameter,
                                         one-caller-parameter
  inlining a helper                      python/function-too-large, python/module-too-large,
                                         python/multi-line-call-argument
  loop-invariant-call, matrix-reduced    default-argument or untangle structural findings"
)]
pub(crate) struct EnhanceArgs {
    #[command(subcommand)]
    command: Option<EnhanceCommand>,
    /// Files or directories to triage across untangle, harden, discover, and optimize.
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
        /// Explicitly choose a subset of tracks (comma-separated: untangle,harden,discover,optimize).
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
        /// Tracks to run (comma-separated: untangle,harden,discover,optimize).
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
    /// The findings of kinds that do not block, which no run or audit counts.
    #[serde(default)]
    pub(crate) advice: usize,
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

/// Surveys all four enhancement tracks in one shared snapshot and single AST parse per file.
pub(crate) fn scan_tracks(root: &Path, paths: &[PathBuf]) -> Result<TriageReport> {
    let top = ledger::git_repository(&paths[0]);
    let tree = Tree {
        top: top.as_deref(),
        shown_from: None,
    };
    let workflows: Vec<WorkflowId> = Track::ALL.iter().map(|track| track.workflow()).collect();
    let ((debt, history), snapshot) = rayon::join(
        || {
            rayon::join(
                || match top.as_deref() {
                    Some(repo) => ledger::recorded_ledger_debt(repo, &workflows, None),
                    None => Ok(BTreeMap::new()),
                },
                || {
                    top.as_deref()
                        .map_or_else(crate::untangle::History::default, |repo| {
                            crate::untangle::History::read(repo, "HEAD")
                        })
                },
            )
        },
        || SurveySnapshot::load(paths, tree, top.as_deref(), "HEAD"),
    );
    let debt = debt?;
    let snapshot = snapshot?;
    let surveyed = survey_tracks_on_snapshot(paths, tree, &snapshot, &history, Track::ALL)?;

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
            .then_with(|| right.advice.cmp(&left.advice))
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

struct TrackDiskCaches {
    harden: Option<crate::ledger::fact_cache::TrackFileCache<crate::harden::CachedFileOutcome>>,
    discover: Option<crate::ledger::fact_cache::TrackFileCache<crate::discover::CachedFileOutcome>>,
    untangle:
        Option<crate::ledger::fact_cache::TrackFileCache<crate::untangle::CachedUntangleFile>>,
    optimize: Option<crate::ledger::fact_cache::TrackFileCache<crate::optimize::Surveyed>>,
}

struct TrackWorkspaces {
    harden: Option<Workspace>,
    discover: Option<Workspace>,
    untangle: Option<Workspace>,
    optimize: Option<Workspace>,
}

struct TrackLintRefs<'a> {
    harden: Option<(&'a Workspace, &'a crate::scan::ScanCache<'a>)>,
    discover: Option<(&'a Workspace, &'a crate::scan::ScanCache<'a>)>,
    untangle: Option<(&'a Workspace, &'a crate::scan::ScanCache<'a>)>,
    optimize: Option<(&'a Workspace, &'a crate::scan::ScanCache<'a>)>,
}

struct PerFileTrackWork {
    harden: Option<crate::harden::FileOutcome>,
    harden_update: Option<(String, crate::harden::CachedFileOutcome)>,
    discover: Option<crate::discover::FileOutcome>,
    discover_update: Option<(String, crate::discover::CachedFileOutcome)>,
    untangle: Option<crate::untangle::Surveyed>,
    untangle_update: Option<(String, crate::untangle::CachedUntangleFile)>,
    optimize: Option<crate::optimize::Surveyed>,
    optimize_update: Option<(String, crate::optimize::Surveyed)>,
}

impl TrackDiskCaches {
    fn open(paths: &[PathBuf], tree: Tree<'_>, tracks: &[Track]) -> Self {
        let want_harden = tracks.contains(&Track::Harden);
        let want_discover = tracks.contains(&Track::Discover);
        let want_untangle = tracks.contains(&Track::Untangle);
        let want_optimize = tracks.contains(&Track::Optimize);
        let ((harden, discover), (untangle, optimize)) = rayon::join(
            || {
                rayon::join(
                    || want_harden.then(|| crate::harden::open_cache(paths, tree)),
                    || want_discover.then(|| crate::discover::open_cache(paths, tree)),
                )
            },
            || {
                rayon::join(
                    || want_untangle.then(|| crate::untangle::open_cache(paths, tree)),
                    || want_optimize.then(|| crate::optimize::open_cache(paths, tree)),
                )
            },
        );
        Self {
            harden,
            discover,
            untangle,
            optimize,
        }
    }

    fn open_workspaces(
        &self,
        paths: &[PathBuf],
        tree: Tree<'_>,
        active: &[&crate::ledger::survey_snapshot::SurveyFile],
        keys: &[String],
    ) -> Result<TrackWorkspaces> {
        let mut harden_has_local = false;
        let mut harden_needed: HashSet<&str> = HashSet::new();
        let mut discover_has_py = false;
        let mut untangle_has_py = false;
        let mut optimize_has_py = false;
        let mut optimize_needed: HashSet<&str> = HashSet::new();

        for (file, key) in active.iter().zip(keys) {
            let mechanical = !file.skip_mechanical();
            let is_py = file.language == ast_grep_language::SupportLang::Python;
            if mechanical
                && let Some(cache) = &self.harden
                && cache.get(key).is_none()
            {
                if LocalRuleLanguages::Ledger.allows(file.language) {
                    harden_has_local = true;
                }
                if is_py {
                    harden_needed.extend(pack::source_modules(&file.text));
                }
            }
            if mechanical
                && is_py
                && let Some(cache) = &self.discover
                && cache.get(key).is_none()
            {
                discover_has_py = true;
            }
            if is_py
                && let Some(cache) = &self.untangle
                && cache.get(key).is_none()
            {
                untangle_has_py = true;
            }
            if mechanical
                && is_py
                && let Some(cache) = &self.optimize
                && cache.get(key).is_none()
            {
                optimize_has_py = true;
                optimize_needed.extend(pack::source_modules(&file.text));
            }
        }

        let ((harden, discover), (untangle, optimize)) = rayon::join(
            || {
                rayon::join(
                    || {
                        harden_has_local
                            .then(|| crate::harden::open_workspace(paths, tree, &harden_needed))
                            .transpose()
                    },
                    || {
                        discover_has_py
                            .then(|| crate::discover::open_workspace(paths, tree))
                            .transpose()
                    },
                )
            },
            || {
                rayon::join(
                    || {
                        untangle_has_py
                            .then(crate::untangle::open_workspace)
                            .transpose()
                    },
                    || {
                        optimize_has_py
                            .then(|| crate::optimize::open_workspace(paths, tree, &optimize_needed))
                            .transpose()
                    },
                )
            },
        );
        Ok(TrackWorkspaces {
            harden: harden?,
            discover: discover?,
            untangle: untangle?,
            optimize: optimize?,
        })
    }
}

fn survey_file_across_tracks(
    file: &crate::ledger::survey_snapshot::SurveyFile,
    key: &str,
    tree: Tree<'_>,
    snapshot: &SurveySnapshot,
    caches: &TrackDiskCaches,
    lint: &TrackLintRefs<'_>,
) -> PerFileTrackWork {
    let mechanical = !file.skip_mechanical();
    let harden_hit = mechanical
        .then(|| caches.harden.as_ref().and_then(|c| c.get(key)).cloned())
        .flatten();
    let discover_hit = mechanical
        .then(|| caches.discover.as_ref().and_then(|c| c.get(key)).cloned())
        .flatten();
    let untangle_hit = caches.untangle.as_ref().and_then(|c| c.get(key)).cloned();
    let optimize_hit = mechanical
        .then(|| caches.optimize.as_ref().and_then(|c| c.get(key)).cloned())
        .flatten();

    let need_parse = (caches.harden.is_some() && mechanical && harden_hit.is_none())
        || (caches.discover.is_some() && mechanical && discover_hit.is_none())
        || (caches.optimize.is_some() && mechanical && optimize_hit.is_none())
        || (caches.untangle.is_some()
            && (untangle_hit.is_none() || crate::untangle::needs_parse_on_cache_hit(file)));

    let root = need_parse.then(|| syntax::parse_as(&file.text, file.language));

    let (harden, harden_update) = if caches.harden.is_some() && mechanical {
        if let Some(hit) = harden_hit {
            (Some(crate::harden::FileOutcome::from_cached(hit)), None)
        } else {
            let parsed = root.as_ref().expect("harden miss parsed");
            let outcome = crate::harden::survey_file_parsed(file, parsed, lint.harden);
            let entry = outcome.to_cached();
            (Some(outcome), Some((key.to_owned(), entry)))
        }
    } else {
        (None, None)
    };

    let (discover, discover_update) = if caches.discover.is_some() && mechanical {
        if let Some(hit) = discover_hit {
            (Some(crate::discover::FileOutcome::from_cached(hit)), None)
        } else {
            let parsed = root.as_ref().expect("discover miss parsed");
            let outcome =
                crate::discover::survey_file_parsed(&snapshot.listing, file, parsed, lint.discover);
            let upd = outcome
                .as_ref()
                .map(|item| (key.to_owned(), item.to_cached()));
            (outcome, upd)
        }
    } else {
        (None, None)
    };

    let (untangle, untangle_update) = if caches.untangle.is_some() {
        if let Some(hit) = untangle_hit {
            let item = crate::untangle::survey_file_from_cache(
                file,
                root.as_ref(),
                &snapshot.listing,
                hit,
            );
            (Some(item), None)
        } else {
            let parsed = root.as_ref().expect("untangle miss parsed");
            let (item, entry) = crate::untangle::survey_file_parsed(
                file,
                parsed,
                tree,
                &snapshot.listing,
                lint.untangle,
            );
            (Some(item), Some((key.to_owned(), entry)))
        }
    } else {
        (None, None)
    };

    let (optimize, optimize_update) = if caches.optimize.is_some() && mechanical {
        if let Some(hit) = optimize_hit {
            (Some(hit), None)
        } else {
            let parsed = root.as_ref().expect("optimize miss parsed");
            let item = crate::optimize::survey_file_parsed(file, parsed, lint.optimize);
            let entry = item.clone();
            (Some(item), Some((key.to_owned(), entry)))
        }
    } else {
        (None, None)
    };

    PerFileTrackWork {
        harden,
        harden_update,
        discover,
        discover_update,
        untangle,
        untangle_update,
        optimize,
        optimize_update,
    }
}

struct CollectedTrackWork {
    harden_outcomes: Vec<crate::harden::FileOutcome>,
    harden_updates: Vec<(String, crate::harden::CachedFileOutcome)>,
    discover_outcomes: Vec<crate::discover::FileOutcome>,
    discover_updates: Vec<(String, crate::discover::CachedFileOutcome)>,
    untangle_outcomes: Vec<crate::untangle::Surveyed>,
    untangle_updates: Vec<(String, crate::untangle::CachedUntangleFile)>,
    optimize_outcomes: Vec<crate::optimize::Surveyed>,
    optimize_updates: Vec<(String, crate::optimize::Surveyed)>,
}

fn collect_track_work(per_file: Vec<PerFileTrackWork>) -> CollectedTrackWork {
    let mut work = CollectedTrackWork {
        harden_outcomes: Vec::new(),
        harden_updates: Vec::new(),
        discover_outcomes: Vec::new(),
        discover_updates: Vec::new(),
        untangle_outcomes: Vec::new(),
        untangle_updates: Vec::new(),
        optimize_outcomes: Vec::new(),
        optimize_updates: Vec::new(),
    };
    for item in per_file {
        if let Some(outcome) = item.harden {
            work.harden_outcomes.push(outcome);
        }
        if let Some(upd) = item.harden_update {
            work.harden_updates.push(upd);
        }
        if let Some(outcome) = item.discover {
            work.discover_outcomes.push(outcome);
        }
        if let Some(upd) = item.discover_update {
            work.discover_updates.push(upd);
        }
        if let Some(outcome) = item.untangle {
            work.untangle_outcomes.push(outcome);
        }
        if let Some(upd) = item.untangle_update {
            work.untangle_updates.push(upd);
        }
        if let Some(outcome) = item.optimize {
            work.optimize_outcomes.push(outcome);
        }
        if let Some(upd) = item.optimize_update {
            work.optimize_updates.push(upd);
        }
    }
    work
}

fn finish_track_surveys(
    caches: &mut TrackDiskCaches,
    per_file: Vec<PerFileTrackWork>,
    tree: Tree<'_>,
    snapshot: &SurveySnapshot,
    history: &crate::untangle::History,
    tracks: &[Track],
) -> Result<Vec<(Track, AuditSurvey)>> {
    let work = collect_track_work(per_file);

    let ((harden_res, discover_res), (untangle_res, optimize_res)) = rayon::join(
        || {
            rayon::join(
                || {
                    caches
                        .harden
                        .as_mut()
                        .map(|cache| {
                            cache.save_updates(work.harden_updates);
                            crate::harden::finish_audit(work.harden_outcomes)
                        })
                        .transpose()
                },
                || {
                    caches
                        .discover
                        .as_mut()
                        .map(|cache| {
                            cache.save_updates(work.discover_updates);
                            crate::discover::finish_audit(work.discover_outcomes)
                        })
                        .transpose()
                },
            )
        },
        || {
            rayon::join(
                || {
                    caches
                        .untangle
                        .as_mut()
                        .map(|cache| {
                            cache.save_updates(work.untangle_updates);
                            crate::untangle::finish_audit(
                                work.untangle_outcomes,
                                tree,
                                &snapshot.listing,
                                history,
                            )
                        })
                        .transpose()
                },
                || {
                    caches
                        .optimize
                        .as_mut()
                        .map(|cache| {
                            cache.save_updates(work.optimize_updates);
                            crate::optimize::finish_audit(&work.optimize_outcomes)
                        })
                        .transpose()
                },
            )
        },
    );
    let mut by_track = BTreeMap::new();
    if let Some(survey) = harden_res? {
        by_track.insert(Track::Harden, survey);
    }
    if let Some(survey) = discover_res? {
        by_track.insert(Track::Discover, survey);
    }
    if let Some(survey) = untangle_res? {
        by_track.insert(Track::Untangle, survey);
    }
    if let Some(survey) = optimize_res? {
        by_track.insert(Track::Optimize, survey);
    }
    let mut out = Vec::with_capacity(tracks.len());
    for &track in tracks {
        if let Some(survey) = by_track.remove(&track) {
            out.push((track, survey));
        }
    }
    Ok(out)
}

/// Surveys the requested enhancement `tracks` in one shared per-file parse pass over `snapshot`.
pub(crate) fn survey_tracks_on_snapshot(
    paths: &[PathBuf],
    tree: Tree<'_>,
    snapshot: &SurveySnapshot,
    history: &crate::untangle::History,
    tracks: &[Track],
) -> Result<Vec<(Track, AuditSurvey)>> {
    let mut caches = TrackDiskCaches::open(paths, tree, tracks);
    let active: Vec<_> = snapshot
        .files
        .iter()
        .filter(|file| !file.minified)
        .collect();
    let keys: Vec<String> = active.iter().map(|file| file.cache_key()).collect();
    let workspaces = caches.open_workspaces(paths, tree, &active, &keys)?;
    let harden_cache = workspaces.harden.as_ref().map(Workspace::scan_cache);
    let discover_cache = workspaces.discover.as_ref().map(Workspace::scan_cache);
    let untangle_cache = workspaces.untangle.as_ref().map(Workspace::scan_cache);
    let optimize_cache = workspaces.optimize.as_ref().map(Workspace::scan_cache);
    let lint = TrackLintRefs {
        harden: workspaces.harden.as_ref().zip(harden_cache.as_ref()),
        discover: workspaces.discover.as_ref().zip(discover_cache.as_ref()),
        untangle: workspaces.untangle.as_ref().zip(untangle_cache.as_ref()),
        optimize: workspaces.optimize.as_ref().zip(optimize_cache.as_ref()),
    };
    let per_file: Vec<PerFileTrackWork> = active
        .par_iter()
        .zip(keys.par_iter())
        .map(|(file, key)| survey_file_across_tracks(file, key, tree, snapshot, &caches, &lint))
        .collect();
    finish_track_surveys(&mut caches, per_file, tree, snapshot, history, tracks)
}

fn build_signal(track: Track, survey: &AuditSurvey, debt: Option<&RecordedDebt>) -> TrackSignal {
    let findings = survey.findings.len();
    let open_fixes = debt.map_or(0, |entry| entry.open_fixes);
    let ledger_status = debt.map(|entry| entry.status.clone());
    let has_running_ledger = ledger_status.as_deref() == Some("running");
    let advice = survey.advice.len();
    let recommended = findings > 0 || advice > 0 || open_fixes > 0 || has_running_ledger;
    let reason = if has_running_ledger {
        format!(
            "active recorded ledger ({open_fixes} open fixes, {findings} current static findings)"
        )
    } else if findings > 0 {
        format!("{findings} static findings across {}", track.purpose())
    } else if advice > 0 {
        format!(
            "{advice} advice findings, which no run has to clear, across {}",
            track.purpose()
        )
    } else {
        format!(
            "0 static findings; optional for manual checklist review of {}",
            track.purpose()
        )
    };
    let mut by_kind = BTreeMap::new();
    for finding in survey.findings.iter().chain(&survey.advice) {
        *by_kind.entry(finding.kind.clone()).or_insert(0) += 1;
    }
    TrackSignal {
        track,
        command: track.command().to_owned(),
        purpose: track.purpose().to_owned(),
        findings,
        advice,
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
            .map(|item| {
                let is_empty = state
                    .signals
                    .iter()
                    .find(|signal| signal.track == item.track)
                    .is_some_and(|signal| {
                        signal.findings == 0
                            && signal.advice == 0
                            && signal.open_fixes == 0
                            && signal.ledger_status.as_deref() != Some("running")
                    });
                if is_empty {
                    format!(
                        "xpd enhance advance {} --track {} --skip --note \"no findings\"",
                        state.run,
                        item.track.as_str()
                    )
                } else {
                    format!("{} start {paths}", item.command)
                }
            }),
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
        state.stage = EnhanceStage::Selecting;
    } else {
        state.selected = build_progress(&chosen, &state.signals);
        state.stage = EnhanceStage::Active;
    }
    state.next_command = compute_next_command(&state);

    durable::run_workflow_decision_loop(
        &ctx,
        DECISIONS,
        start.receipt,
        &mut state,
        |current| current.stage == EnhanceStage::Complete,
        apply_decision,
    )
    .await?;
    Ok(state)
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
            let has_active = state
                .selected
                .iter()
                .any(|item| item.status == TrackStatus::Active);
            if has_active {
                state.stage = EnhanceStage::Active;
            } else if let Some(next_idx) = state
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
    durable::enqueue_workflow_decision(client, run_id, DECISIONS, receipt, decision, "enhance")
        .await
}

async fn wait_for_receipt(client: &Client, run_id: &str, receipt: &str) -> Result<EnhanceRun> {
    durable::wait_for_workflow_receipt(
        client,
        run_id,
        receipt,
        WAIT_TIMEOUT,
        "enhance",
        "enhance run",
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

fn read_state(status: OrchestrationStatus) -> Result<Option<EnhanceRun>> {
    durable::read_workflow_state(status, "enhance")
}

fn store_path(root: &Path, run: &str, mode: StoreMode) -> Result<PathBuf> {
    let store_mode = match mode {
        StoreMode::Create => durable::LocalStoreMode::Create,
        StoreMode::Existing => durable::LocalStoreMode::Existing,
    };
    durable::local_run_store_path(
        root,
        "xpd/enhance",
        run,
        store_mode,
        "enhance",
        "enhance run",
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
                        "  [{tag}] {:<8} {} findings, {} advice ({})",
                        signal.track.as_str(),
                        signal.findings,
                        signal.advice,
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
