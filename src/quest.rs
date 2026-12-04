//! `xpd quest`: RPG-inspired durable meta-workflow that guides a user from a blank idea or rough
//! notes through clarification into a sequenced route of `xpd` workflows.
//!
//! Each quest lives in a local Duroxide SQLite store under
//! `$XDG_STATE_HOME/xpd/quests/<project-sha256>/<run>.sqlite`.

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use crate::rusqlite_provider::RusqliteProvider;
use anyhow::{Context, Result, ensure};
use clap::Subcommand;
use duroxide::runtime::Runtime;
use duroxide::runtime::registry::{ActivityRegistry, OrchestrationRegistry};
use duroxide::{Client, OrchestrationContext};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::ledger::durable;
use crate::ledger::{self, WorkflowId};
use crate::output::Format;
use crate::source;

const ORCHESTRATION: &str = "xpd.quest.workflow";
const ACT_SURVEY: &str = "xpd.quest.survey";
const DECISIONS: &str = "xpd.quest.decisions";
const WAIT_TIMEOUT: Duration = Duration::from_secs(3600);
const QUEST_GUIDE: &str = include_str!("../skills/xpd-quest/SKILL.md");

/// Guided RPG-style meta-workflow for discovering and stepping through `xpd` workflows.
#[derive(Debug, Subcommand)]
pub(crate) enum QuestCommand {
    /// Print the `xpd-quest` handbook skill.
    Guide,
    /// Start a new quest from scratch or with initial goal notes.
    Start {
        /// Optional free-form goal or notes describing what you want to achieve.
        #[arg(trailing_var_arg = true)]
        goal: Vec<String>,
        /// Read additional goal notes from a Markdown or text file.
        #[arg(long, value_name = "FILE")]
        file: Option<PathBuf>,
        /// Output format. Default: text on a terminal, json otherwise.
        #[arg(long, value_enum)]
        format: Option<Format>,
    },
    /// Add clarifying answers or extra notes to refine the quest route and next step.
    Clarify {
        /// The quest UUID returned by `xpd quest start`.
        run: Uuid,
        /// Additional goal notes or constraints.
        #[arg(long)]
        note: Option<String>,
        /// Answer one clarifying question as `key=value`. Repeat for multiple answers.
        #[arg(long = "answer", value_name = "KEY=VALUE")]
        answers: Vec<String>,
        /// Read extra notes from a file.
        #[arg(long, value_name = "FILE")]
        file: Option<PathBuf>,
        /// Output format. Default: text on a terminal, json otherwise.
        #[arg(long, value_enum)]
        format: Option<Format>,
    },
    /// Complete or skip the current objective, re-check ledgers, and advance to the next step.
    Advance {
        /// The quest UUID returned by `xpd quest start`.
        run: Uuid,
        /// Specific objective id to update instead of the currently active objective.
        #[arg(long)]
        step: Option<String>,
        /// Mark the objective skipped instead of completed.
        #[arg(long)]
        skip: bool,
        /// Outcome note recorded in the quest log.
        #[arg(long)]
        note: Option<String>,
        /// Output format. Default: text on a terminal, json otherwise.
        #[arg(long, value_enum)]
        format: Option<Format>,
    },
    /// Show the quest log, open clarifying questions, completed objectives, and next step.
    Status {
        /// The quest UUID returned by `xpd quest start`.
        run: Uuid,
        /// Output format. Default: text on a terminal, json otherwise.
        #[arg(long, value_enum)]
        format: Option<Format>,
    },
    /// Re-survey project state and recover an interrupted quest.
    Resume {
        /// The quest UUID returned by `xpd quest start`.
        run: Uuid,
        /// Output format. Default: text on a terminal, json otherwise.
        #[arg(long, value_enum)]
        format: Option<Format>,
    },
}

/// Snapshot of workspace signals gathered without executing user code.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct WorkspaceSnapshot {
    python_files: usize,
    has_pyproject: bool,
    detected_domains: Vec<String>,
    open_ledgers: Vec<String>,
}

/// One clarifying question posed when a quest starts blank or ambiguous.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ClarifyingQuestion {
    key: String,
    prompt: String,
    choices: Vec<String>,
}

/// Status of one objective in the quest log.
type ObjectiveStatus = durable::QueueWireStatus;

/// One concrete step in the quest log mapped to an `xpd` command or workflow.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct QuestObjective {
    id: String,
    title: String,
    workflow: String,
    command: String,
    why: String,
    status: ObjectiveStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

/// Lifecycle stage of a durable `xpd quest` run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum QuestStage {
    Surveying,
    Clarifying,
    Active,
    Complete,
    Error,
}

/// Durable quest state mirrored via `set_custom_status`.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct QuestRun {
    run: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    goal: Option<String>,
    notes: Vec<String>,
    answers: BTreeMap<String, String>,
    stage: QuestStage,
    workspace: WorkspaceSnapshot,
    questions: Vec<ClarifyingQuestion>,
    objectives: Vec<QuestObjective>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    next_action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StartInput {
    goal: Option<String>,
    notes: Vec<String>,
    receipt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
enum Decision {
    Clarify {
        notes: Vec<String>,
        answers: BTreeMap<String, String>,
    },
    Advance {
        step: Option<String>,
        skip: bool,
        note: Option<String>,
    },
    Resume,
}

impl QuestCommand {
    /// Runs `xpd quest guide` or one durable quest workflow command.
    pub(crate) fn run(self, default_format: Format) -> Result<ExitCode> {
        if matches!(self, Self::Guide) {
            return Ok(crate::output::print_out(QUEST_GUIDE));
        }
        let root = env::current_dir()?.canonicalize()?;
        let format = match &self {
            Self::Start { format, .. }
            | Self::Clarify { format, .. }
            | Self::Advance { format, .. }
            | Self::Status { format, .. }
            | Self::Resume { format, .. } => format.unwrap_or(default_format),
            Self::Guide => unreachable!(),
        };
        let observing = matches!(self, Self::Status { .. });
        let run_id = match &self {
            Self::Start { .. } => Uuid::new_v4(),
            Self::Clarify { run, .. }
            | Self::Advance { run, .. }
            | Self::Status { run, .. }
            | Self::Resume { run, .. } => *run,
            Self::Guide => unreachable!(),
        }
        .simple()
        .to_string();

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .context("cannot build the Tokio runtime for quest")?;
        let state = runtime.block_on(execute(self, root, &run_id))?;
        print_quest(&state, format)?;
        if observing {
            return Ok(ExitCode::SUCCESS);
        }
        Ok(match state.stage {
            QuestStage::Error => ExitCode::from(2),
            _ => ExitCode::SUCCESS,
        })
    }
}

fn read_note_file(path: Option<&Path>) -> Result<Option<String>> {
    let Some(path) = path else { return Ok(None) };
    let text = fs::read_to_string(path)
        .with_context(|| format!("cannot read quest notes file {}", path.display()))?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(trimmed.to_owned()))
    }
}

fn parse_answers(raw: &[String]) -> Result<BTreeMap<String, String>> {
    let mut map = BTreeMap::new();
    for entry in raw {
        let (key, value) = entry
            .split_once('=')
            .with_context(|| format!("expected --answer KEY=VALUE, got `{entry}`"))?;
        let key = key.trim();
        let value = value.trim();
        ensure!(
            !key.is_empty() && !value.is_empty(),
            "empty key or value in `{entry}`"
        );
        map.insert(key.to_owned(), value.to_owned());
    }
    Ok(map)
}

fn survey_workspace(root: &Path) -> WorkspaceSnapshot {
    let has_pyproject = root.join("pyproject.toml").is_file();
    let files = source::python_files(&[root.to_path_buf()]).unwrap_or_default();
    let mut domains = BTreeSet::new();
    for file in files.iter().take(200) {
        let Ok(text) = fs::read_to_string(file) else {
            continue;
        };
        let lower = text.to_lowercase();
        if lower.contains("statsforecast")
            || lower.contains("mlforecast")
            || lower.contains("hierarchicalforecast")
            || lower.contains("arch.")
            || lower.contains("statsmodels.tsa")
        {
            domains.insert("time-series".to_owned());
        }
        if lower.contains("sklearn")
            || lower.contains("lightgbm")
            || lower.contains("xgboost")
            || lower.contains("mapie")
            || lower.contains("optuna")
            || lower.contains("shap")
            || lower.contains("fippy")
            || lower.contains("effector")
            || lower.contains("optbinning")
            || lower.contains("interpret")
            || lower.contains("venn_abers")
            || lower.contains("model_diagnostics")
            || lower.contains("pymc")
        {
            domains.insert("modeling".to_owned());
        }
        if lower.contains("plotly") || lower.contains("matplotlib") || lower.contains("seaborn") {
            domains.insert("charts".to_owned());
        }
        if has_any(&lower, TABLE_CODE_TERMS) {
            domains.insert("tables".to_owned());
        }
        if has_any(&lower, VIEW_CODE_TERMS) {
            domains.insert("views".to_owned());
        }
        if lower.contains("cvxpy") || lower.contains("pymoo") || lower.contains("skfolio") {
            domains.insert("math-opt".to_owned());
        }
        if lower.contains("import dspy") || lower.contains("from dspy") {
            domains.insert("dspy".to_owned());
        }
        if lower.contains("manimgx") {
            domains.insert("animate".to_owned());
        }
        if lower.contains("pandas") || lower.contains("polars") || lower.contains("skrub") {
            domains.insert("data-prep".to_owned());
        }
    }
    let mut open_ledgers = match ledger::git_repository(root) {
        Some(repo) => ledger::recorded_ledger_debt(&repo, WorkflowId::ALL, None)
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, debt)| debt.status == "running")
            .map(|(workflow, _)| workflow.cli_path().to_owned())
            .collect(),
        None => Vec::new(),
    };
    if let Ok(Some(doctor_debt)) = crate::doctor::workflow::read_doctor_debt(root)
        && doctor_debt.status == "running"
    {
        open_ledgers.push("doctor".to_owned());
    }
    if has_pyproject
        && crate::doctor::audit_summary(root).is_some_and(|summary| summary.has_blocking())
    {
        domains.insert("doctor".to_owned());
    }
    WorkspaceSnapshot {
        python_files: files.len(),
        has_pyproject,
        detected_domains: domains.into_iter().collect(),
        open_ledgers,
    }
}

fn combined_intent(state: &QuestRun) -> String {
    let mut parts = Vec::new();
    if let Some(goal) = &state.goal {
        parts.push(goal.as_str());
    }
    for note in &state.notes {
        parts.push(note.as_str());
    }
    for value in state.answers.values() {
        parts.push(value.as_str());
    }
    parts.join(" ").to_lowercase()
}

fn objective(id: &str, title: &str, workflow: &str, command: &str, why: &str) -> QuestObjective {
    QuestObjective {
        id: id.to_owned(),
        title: title.to_owned(),
        workflow: workflow.to_owned(),
        command: command.to_owned(),
        why: why.to_owned(),
        status: ObjectiveStatus::Pending,
        note: None,
    }
}

fn has_any(intent: &str, terms: &[&str]) -> bool {
    terms.iter().any(|term| intent.contains(term))
}

fn append_ml_objectives(intent: &str, steps: &mut Vec<QuestObjective>) {
    let wants_forecast = has_any(
        intent,
        &[
            "forecast",
            "time series",
            "time-series",
            "seasonality",
            "demand",
            "horizon",
        ],
    );
    let wants_model = has_any(
        intent,
        &[
            "model", "predict", "classify", "regress", "pipeline", "ml", "train", "calibrat",
        ],
    );
    let wants_features = has_any(
        intent,
        &["feature", "lag", "encoding", "ablation", "leakage"],
    );
    let wants_data = has_any(
        intent,
        &[
            "data", "clean", "csv", "parquet", "join", "impute", "prep", "dataset",
        ],
    );
    if wants_data || wants_forecast || wants_model {
        steps.push(objective(
            "data-prep",
            "Audit raw data, joins, nulls, and splits",
            "data-prep",
            "xpd data-prep . --format json",
            "Catch ingestion, join, leakage, and scaling bugs before downstream work.",
        ));
    }
    if wants_forecast {
        steps.push(objective(
            "time-series",
            "Inspect cadence, intermittency, seasonality, and breaks",
            "time-series",
            "xpd time-series . --format json",
            "Establish series properties and group coherence before picking a forecaster.",
        ));
    }
    if wants_features || wants_model || wants_forecast {
        steps.push(objective(
            "feature-engineering",
            "Design and verify domain features on development folds",
            "feature-engineering",
            "xpd feature-engineering . --format json",
            "Verify cutoff safety, transforms, grouping, and measured fold lift.",
        ));
    }
    if wants_model || wants_forecast {
        steps.push(objective(
            "modeling",
            "Compare baselines, candidate families, and calibration",
            "modeling",
            "xpd modeling . --format json",
            "Validate model selection, splitters, metrics, and conformal intervals.",
        ));
    }
}

const ANIMATE_TERMS: &[&str] = &[
    "animate",
    "animation",
    "video",
    "manim",
    "explainer",
    "motion",
];
const DSPY_TERMS: &[&str] = &[
    "dspy",
    "promptor",
    "gepa",
    "mipro",
    "miprov2",
    "dspy.react",
    "dspy.predict",
    "dspy.signature",
    "dspy.module",
    "chainofthought",
    "jsonadapter",
    "xmladapter",
];
const MATH_OPT_TERMS: &[&str] = &[
    "cvxpy",
    "pymoo",
    "skfolio",
    "portfolio",
    "solver",
    "pareto",
    "linear program",
    "convex",
];
/// Words of a goal that ask for a chart, a presentation table or a multi-panel view.
const PRESENT_TERMS: &[&str] = &[
    "chart",
    "plot",
    "graph",
    "figure",
    "dashboard",
    "table",
    "ag grid",
    "heatmap",
    "choropleth",
    "geospatial",
    "sankey",
    "treemap",
    "subplot",
    "facet",
    "visual",
    "tufte",
    "plotly",
    "matplotlib",
    "seaborn",
];
/// Code in a lowercased Python file that builds a presentation table, for `xpd tables`.
const TABLE_CODE_TERMS: &[&str] = &["go.table", "dash_ag_grid", "great_tables", ".style."];
/// Code in a lowercased Python file that builds a multi-panel, map, network, hierarchy or flow
/// view, for `xpd views`.
const VIEW_CODE_TERMS: &[&str] = &[
    "import dash",
    "from dash",
    "make_subplots",
    "plt.subplots",
    "facet_col",
    "facet_row",
    "choropleth",
    "scatter_geo",
    "scatter_map",
    "go.sankey",
    "treemap",
    "sunburst",
    "networkx",
];
const PERF_TERMS: &[&str] = &[
    "fast",
    "faster",
    "speed",
    "slow",
    "memory",
    "latency",
    "benchmark",
    "perf",
    "optimize",
];
const ENHANCE_TERMS: &[&str] = &[
    "clean up", "cleanup", "refactor", "untangle", "harden", "discover", "enhance", "improve",
    "audit", "messy", "reliable", "flaky", "shim", "shims", "alias", "aliases",
];

fn append_specialist_objectives(intent: &str, steps: &mut Vec<QuestObjective>) {
    if has_any(intent, ANIMATE_TERMS) {
        steps.push(objective(
            "animate-guide",
            "Pick animation primitives and plan the scene",
            "animate",
            "xpd animate guide",
            "Review ManimGX workflow and sibling primitives before authoring the scene.",
        ));
        steps.push(objective(
            "animate-start",
            "Render a durable preview and iterate to final approval",
            "animate",
            "xpd animate start <scene.py> <SceneClass>",
            "Run durable preview, revision, and final render stages in xpd animate.",
        ));
    }
    if has_any(intent, DSPY_TERMS) {
        steps.push(objective(
            "dspy",
            "Select and verify DSPy 3.5 modules, typed signatures, concurrency, and optimizers",
            "dspy",
            "xpd dspy . --format json",
            "Check LM/context hygiene, Parallel/batch concurrency, typed adapters, and optimizer configuration.",
        ));
    }
    if has_any(intent, MATH_OPT_TERMS) {
        steps.push(objective(
            "math-opt",
            "Verify optimization formulation, solver status, and residuals",
            "math-opt",
            "xpd math-opt . --format json",
            "Validate DCP rules, units, Pareto convergence, or portfolio holdout hygiene.",
        ));
    }
    if has_any(intent, PRESENT_TERMS) {
        steps.push(objective(
            "present",
            "Triage charts, tables, views, and animations across presentation tracks",
            "present",
            "xpd present . --format json",
            "Detect charts, presentation tables, multi-panel or geospatial views, and ManimGX scenes, then run the matching ledgers (`xpd charts`, `xpd tables`, `xpd views`, `xpd animate`).",
        ));
    }
    if has_any(intent, PERF_TERMS) {
        steps.push(objective(
            "optimize",
            "Measure baseline, targets, comparators, and hardware ceilings before tuning",
            "optimize",
            "xpd optimize . --format json",
            "Eliminate measured CPU, memory, and I/O waste using honest-performance evidence.",
        ));
    }
    if has_any(intent, ENHANCE_TERMS) {
        steps.push(objective(
            "enhance",
            "Triage codebase reliability, searchability, coupling, and speed",
            "enhance",
            "xpd enhance start .",
            "Inspect harden, discover, untangle, and optimize signals and run the chosen tracks.",
        ));
    }
}

fn derive_objectives(intent: &str, workspace: &WorkspaceSnapshot) -> Vec<QuestObjective> {
    let mut steps = Vec::new();
    let wants_doctor = has_any(
        intent,
        &[
            "doctor",
            "ruff",
            "pytest",
            "pyproject",
            "packaging",
            "linting",
            "type checking",
            "setup",
            "toolchain",
        ],
    ) || workspace.open_ledgers.iter().any(|l| l == "doctor");
    if wants_doctor && workspace.has_pyproject {
        steps.push(objective(
            "doctor-converge",
            "Verify and converge project tooling, formatting, linting, typing, testing, and packaging",
            "doctor",
            "xpd doctor --check",
            "Align pyproject.toml, overlays, and managed test guards via the durable doctor workflow.",
        ));
    }
    append_specialist_objectives(intent, &mut steps);
    append_ml_objectives(intent, &mut steps);
    if steps.is_empty() && !intent.trim().is_empty() {
        steps.push(objective(
            "discover-libraries",
            "Search xpd's library catalog for matching tools and playbooks",
            "find",
            "xpd find \"<your task>\" --format json",
            "Find existing libraries, rules, and playbooks before writing custom code.",
        ));
        if workspace.python_files > 0 {
            steps.push(objective(
                "audit-baseline",
                "Capture a read-only baseline of the current repository",
                "audit",
                "xpd audit . --format json",
                "See current lint issues, workflow signals, and recorded debt in one view.",
            ));
            steps.push(objective(
                "enhance",
                "Run recommended codebase improvements",
                "enhance",
                "xpd enhance start .",
                "Let xpd recommend which of harden, discover, untangle, and optimize apply here.",
            ));
        }
    }
    steps
}

fn default_questions(workspace: &WorkspaceSnapshot) -> Vec<ClarifyingQuestion> {
    let mut choices = vec![
        "Build or improve a data or ML pipeline".to_owned(),
        "Clean up, harden, or speed up existing code".to_owned(),
        "Design or review charts and tables".to_owned(),
        "Create a ManimGX explainer animation".to_owned(),
        "Formulate or check a mathematical optimization model".to_owned(),
        "Build, review, or optimize a DSPy 3.5 program".to_owned(),
    ];
    if !workspace.detected_domains.is_empty() {
        choices.insert(
            0,
            format!(
                "Work on detected repo area ({})",
                workspace.detected_domains.join(", ")
            ),
        );
    }
    vec![
        ClarifyingQuestion {
            key: "outcome".to_owned(),
            prompt: "What outcome do you want from this quest?".to_owned(),
            choices,
        },
        ClarifyingQuestion {
            key: "scope".to_owned(),
            prompt: "Which files, data, or problem area should we focus on first?".to_owned(),
            choices: vec![
                "Whole repository (.)".to_owned(),
                "A specific folder or script".to_owned(),
                "Starting from scratch".to_owned(),
            ],
        },
    ]
}

fn refresh_plan(state: &mut QuestRun) {
    let intent = combined_intent(state);
    if intent.trim().is_empty() {
        state.questions = default_questions(&state.workspace);
        state.objectives.clear();
        state.stage = QuestStage::Clarifying;
        state.next_action = Some(format!(
            "xpd quest clarify {} --note \"<what you want to achieve>\"",
            state.run
        ));
        return;
    }

    let previous_status: BTreeMap<String, (ObjectiveStatus, Option<String>)> = state
        .objectives
        .iter()
        .map(|obj| (obj.id.clone(), (obj.status, obj.note.clone())))
        .collect();
    let mut derived = derive_objectives(&intent, &state.workspace);
    for item in &mut derived {
        if let Some((status, note)) = previous_status.get(&item.id) {
            item.status = *status;
            item.note.clone_from(note);
        }
    }
    if !derived
        .iter()
        .any(|item| item.status == ObjectiveStatus::Active)
        && let Some(first_pending) = derived
            .iter_mut()
            .find(|item| item.status == ObjectiveStatus::Pending)
    {
        first_pending.status = ObjectiveStatus::Active;
    }

    state.questions.clear();
    state.objectives = derived;
    if let Some(active) = state
        .objectives
        .iter()
        .find(|item| item.status == ObjectiveStatus::Active)
    {
        state.stage = QuestStage::Active;
        state.next_action = Some(active.command.clone());
    } else if !state.objectives.is_empty() {
        state.stage = QuestStage::Complete;
        state.next_action = None;
    } else {
        state.stage = QuestStage::Clarifying;
        state.questions = default_questions(&state.workspace);
        state.next_action = Some(format!(
            "xpd quest clarify {} --note \"<clarify your goal>\"",
            state.run
        ));
    }
}

async fn orchestrate(ctx: OrchestrationContext, start: StartInput) -> Result<QuestRun, String> {
    let mut state = QuestRun {
        run: ctx.instance_id(),
        goal: start.goal,
        notes: start.notes,
        answers: BTreeMap::new(),
        stage: QuestStage::Surveying,
        workspace: WorkspaceSnapshot::default(),
        questions: Vec::new(),
        objectives: Vec::new(),
        next_action: None,
        error: None,
    };
    durable::publish_workflow_state(&ctx, &state)?;

    match ctx
        .schedule_activity_typed::<_, WorkspaceSnapshot>(ACT_SURVEY, &())
        .await
    {
        Ok(snapshot) => state.workspace = snapshot,
        Err(error) => {
            state.stage = QuestStage::Error;
            state.error = Some(error);
            durable::publish_workflow_error(&ctx, &start.receipt, &state, state.error.as_deref())?;
            return Ok(state);
        }
    }
    refresh_plan(&mut state);

    durable::run_workflow_decision_loop(
        &ctx,
        DECISIONS,
        start.receipt,
        &mut state,
        |current| current.stage == QuestStage::Complete,
        apply_decision,
    )
    .await?;
    Ok(state)
}

async fn apply_decision(
    ctx: &OrchestrationContext,
    state: &mut QuestRun,
    decision: Decision,
) -> Result<()> {
    match decision {
        Decision::Clarify { notes, answers } => {
            ensure!(
                !notes.is_empty() || !answers.is_empty(),
                "pass --note, --file, or --answer KEY=VALUE to clarify the quest"
            );
            state.notes.extend(notes);
            state.answers.extend(answers);
            state.workspace = ctx
                .schedule_activity_typed::<_, WorkspaceSnapshot>(ACT_SURVEY, &())
                .await
                .map_err(anyhow::Error::msg)?;
            refresh_plan(state);
        }
        Decision::Advance { step, skip, note } => {
            ensure!(
                state.stage == QuestStage::Active,
                "clarify the quest goal first with `xpd quest clarify`"
            );
            let target_idx = match step {
                Some(id) => Some(
                    state
                        .objectives
                        .iter()
                        .position(|item| item.id == id)
                        .with_context(|| format!("quest objective `{id}` not found"))?,
                ),
                None => None,
            };
            state.workspace = ctx
                .schedule_activity_typed::<_, WorkspaceSnapshot>(ACT_SURVEY, &())
                .await
                .map_err(anyhow::Error::msg)?;
            let open_ledgers = &state.workspace.open_ledgers;
            let mut queue = durable::TrackQueue::from_wire(
                std::mem::take(&mut state.objectives)
                    .into_iter()
                    .map(|item| {
                        let status = item.status;
                        (item, status)
                    })
                    .collect(),
            );
            let outcome = if skip {
                durable::QueueOutcome::Skipped
            } else {
                durable::QueueOutcome::Completed
            };
            let result = queue.advance(target_idx, outcome, |settled| {
                let running = open_ledgers
                    .iter()
                    .any(|ledger| ledger == &settled.workflow || ledger.ends_with(&format!(" {}", settled.workflow)));
                ensure!(
                    skip || !running,
                    "the recorded `{}` ledger is still running; finish it first, or pass --skip with --note",
                    settled.workflow
                );
                Ok(())
            });
            state.objectives = queue
                .into_wire()
                .into_iter()
                .map(|(mut item, status)| {
                    item.status = status;
                    item
                })
                .collect();
            let (settled_idx, next_stage) = result?;
            if note.is_some() {
                state.objectives[settled_idx].note = note;
            }
            match next_stage {
                durable::QueueStage::Active => {
                    state.stage = QuestStage::Active;
                    state.next_action = state
                        .objectives
                        .iter()
                        .find(|item| item.status == ObjectiveStatus::Active)
                        .map(|item| item.command.clone());
                }
                durable::QueueStage::Complete => {
                    state.stage = QuestStage::Complete;
                    state.next_action = None;
                }
            }
        }
        Decision::Resume => {
            state.workspace = ctx
                .schedule_activity_typed::<_, WorkspaceSnapshot>(ACT_SURVEY, &())
                .await
                .map_err(anyhow::Error::msg)?;
            state.error = None;
            refresh_plan(state);
        }
    }
    Ok(())
}

async fn execute(command: QuestCommand, root: PathBuf, run_id: &str) -> Result<QuestRun> {
    let mode = if matches!(command, QuestCommand::Start { .. }) {
        durable::LocalStoreMode::Create
    } else {
        durable::LocalStoreMode::Existing
    };
    let (_, provider, client) =
        durable::open_local_workflow_store(&root, "xpd/quests", run_id, mode, "quest", "quest")
            .await?;

    if matches!(command, QuestCommand::Status { .. }) {
        return durable::read_mirrored_workflow_state(&client, run_id, None, "quest")
            .await?
            .with_context(|| format!("quest {run_id} has no saved state"));
    }

    let worker = start_worker(Arc::clone(&provider), Arc::from(root.as_path())).await;
    let receipt = Uuid::new_v4().simple().to_string();
    let result = async {
        match command {
            QuestCommand::Start { goal, file, .. } => {
                let joined = goal.join(" ").trim().to_owned();
                let goal = (!joined.is_empty()).then_some(joined);
                let mut notes = Vec::new();
                if let Some(extra) = read_note_file(file.as_deref())? {
                    notes.push(extra);
                }
                client
                    .start_orchestration_typed(
                        run_id,
                        ORCHESTRATION,
                        &StartInput {
                            goal,
                            notes,
                            receipt: receipt.clone(),
                        },
                    )
                    .await?;
            }
            QuestCommand::Clarify {
                note,
                answers,
                file,
                ..
            } => {
                let mut notes = Vec::new();
                if let Some(text) = note.filter(|text| !text.trim().is_empty()) {
                    notes.push(text.trim().to_owned());
                }
                if let Some(extra) = read_note_file(file.as_deref())? {
                    notes.push(extra);
                }
                let parsed = parse_answers(&answers)?;
                enqueue(
                    &client,
                    run_id,
                    &receipt,
                    Decision::Clarify {
                        notes,
                        answers: parsed,
                    },
                )
                .await?;
            }
            QuestCommand::Advance {
                step, skip, note, ..
            } => {
                enqueue(
                    &client,
                    run_id,
                    &receipt,
                    Decision::Advance { step, skip, note },
                )
                .await?;
            }
            QuestCommand::Resume { .. } => {
                enqueue(&client, run_id, &receipt, Decision::Resume).await?;
            }
            QuestCommand::Guide | QuestCommand::Status { .. } => unreachable!(),
        }
        wait_for_receipt(&client, run_id, &receipt).await
    }
    .await;
    worker.shutdown(None).await;
    result
}

async fn enqueue(client: &Client, run_id: &str, receipt: &str, decision: Decision) -> Result<()> {
    durable::enqueue_workflow_decision(client, run_id, DECISIONS, receipt, decision, "quest").await
}

async fn wait_for_receipt(client: &Client, run_id: &str, receipt: &str) -> Result<QuestRun> {
    durable::wait_for_workflow_receipt(client, run_id, receipt, WAIT_TIMEOUT, "quest", "quest")
        .await
}

async fn start_worker(provider: Arc<RusqliteProvider>, root: Arc<Path>) -> Arc<Runtime> {
    durable::init_workflow_tracing("warn");
    let survey_root = Arc::clone(&root);
    let activities = ActivityRegistry::builder()
        .register_typed(ACT_SURVEY, move |_, (): ()| {
            let root = Arc::clone(&survey_root);
            async move {
                tokio::task::spawn_blocking(move || survey_workspace(&root))
                    .await
                    .map_err(|err| err.to_string())
            }
        })
        .build();
    let orchestrations = OrchestrationRegistry::builder()
        .register_typed(ORCHESTRATION, orchestrate)
        .build();
    Runtime::start_with_store(provider, activities, orchestrations).await
}

fn print_quest(state: &QuestRun, format: Format) -> Result<()> {
    match format {
        Format::Json => {
            println!("{}", serde_json::to_string(state)?);
        }
        Format::Text => {
            let label = match state.stage {
                QuestStage::Surveying => "surveying",
                QuestStage::Clarifying => "awaiting clarification",
                QuestStage::Active => "active",
                QuestStage::Complete => "complete",
                QuestStage::Error => "error",
            };
            println!("Quest {} ({label})", state.run);
            if let Some(goal) = &state.goal {
                println!("Goal: {goal}");
            }
            if !state.workspace.detected_domains.is_empty() {
                println!(
                    "Detected workspace domains: {}",
                    state.workspace.detected_domains.join(", ")
                );
            }
            if !state.workspace.open_ledgers.is_empty() {
                println!(
                    "Open xpd ledgers: {}",
                    state.workspace.open_ledgers.join(", ")
                );
            }
            if !state.questions.is_empty() {
                println!("Clarifying questions:");
                for question in &state.questions {
                    println!("  - [{}] {}", question.key, question.prompt);
                    for choice in &question.choices {
                        println!("      * {choice}");
                    }
                }
            }
            if !state.objectives.is_empty() {
                println!("Quest log:");
                for item in &state.objectives {
                    let mark = match item.status {
                        ObjectiveStatus::Pending => "pending",
                        ObjectiveStatus::Active => "ACTIVE",
                        ObjectiveStatus::Completed => "done",
                        ObjectiveStatus::Skipped => "skipped",
                    };
                    let note = item
                        .note
                        .as_deref()
                        .map_or(String::new(), |text| format!(" — {text}"));
                    println!(
                        "  [{mark}] {} ({}) — {}{note}",
                        item.id, item.workflow, item.title
                    );
                    if item.status == ObjectiveStatus::Active {
                        println!("      Command: {}", item.command);
                        println!("      Why: {}", item.why);
                    }
                }
            }
            if let Some(next) = &state.next_action {
                println!("Next: {next}");
            }
            if let Some(error) = &state.error {
                println!("Error: {error}");
            }
        }
    }
    Ok(())
}
