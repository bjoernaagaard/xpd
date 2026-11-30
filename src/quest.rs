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

use anyhow::{Context, Result, bail, ensure};
use clap::Subcommand;
use duroxide::providers::sqlite::SqliteProvider;
use duroxide::runtime::Runtime;
use duroxide::runtime::registry::{ActivityRegistry, OrchestrationRegistry};
use duroxide::{Client, OrchestrationContext, OrchestrationStatus};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ObjectiveStatus {
    Pending,
    Active,
    Completed,
    Skipped,
}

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

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Request {
    receipt: String,
    decision: Decision,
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
        {
            domains.insert("modeling".to_owned());
        }
        if lower.contains("plotly")
            || lower.contains("matplotlib")
            || lower.contains("seaborn")
            || lower.contains("dash")
        {
            domains.insert("charts".to_owned());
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
    let open_ledgers = match ledger::git_repository(root) {
        Some(repo) => ledger::recorded_ledger_debt(&repo, WorkflowId::ALL)
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, debt)| debt.status == "running")
            .map(|(workflow, _)| workflow.cli_path().to_owned())
            .collect(),
        None => Vec::new(),
    };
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
        steps.push(objective(
            "gates",
            "Verify the end-to-end saved pipeline contract",
            "gates",
            "xpd gates start --contract <contract.json> --train <train.py> --predict <predict.py> --features <features.py>",
            "Prove check, graph, raw refit, and train/predict equivalence in one durable run.",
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
const CHART_TERMS: &[&str] = &[
    "chart",
    "plot",
    "graph",
    "dashboard",
    "table",
    "visual",
    "tufte",
    "plotly",
    "matplotlib",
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
    if has_any(intent, CHART_TERMS) {
        steps.push(objective(
            "charts",
            "Design and review charts and tables against ten visualization and table books",
            "charts",
            "xpd charts . --format json",
            "Check visual integrity, color safety, uncertainty display, and table clarity.",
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
    ctx.set_custom_status(serde_json::to_string(&state).map_err(|err| err.to_string())?);

    match ctx
        .schedule_activity_typed::<_, WorkspaceSnapshot>(ACT_SURVEY, &())
        .await
    {
        Ok(snapshot) => state.workspace = snapshot,
        Err(error) => {
            state.stage = QuestStage::Error;
            state.error = Some(error);
            ctx.set_custom_status(serde_json::to_string(&state).map_err(|err| err.to_string())?);
            ctx.set_kv_value_typed(&start.receipt, &state.error);
            return Ok(state);
        }
    }
    refresh_plan(&mut state);

    let mut receipt = start.receipt;
    let mut rejection = None::<String>;
    loop {
        ctx.set_custom_status(serde_json::to_string(&state).map_err(|err| err.to_string())?);
        ctx.set_kv_value_typed(&receipt, &rejection);
        if state.stage == QuestStage::Complete {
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
            let idx = match step {
                Some(id) => state
                    .objectives
                    .iter()
                    .position(|item| item.id == id)
                    .with_context(|| format!("quest objective `{id}` not found"))?,
                None => state
                    .objectives
                    .iter()
                    .position(|item| item.status == ObjectiveStatus::Active)
                    .context("no active quest objective left")?,
            };
            state.objectives[idx].status = if skip {
                ObjectiveStatus::Skipped
            } else {
                ObjectiveStatus::Completed
            };
            if note.is_some() {
                state.objectives[idx].note = note;
            }
            state.workspace = ctx
                .schedule_activity_typed::<_, WorkspaceSnapshot>(ACT_SURVEY, &())
                .await
                .map_err(anyhow::Error::msg)?;
            if let Some(next) = state
                .objectives
                .iter_mut()
                .find(|item| item.status == ObjectiveStatus::Pending)
            {
                next.status = ObjectiveStatus::Active;
                state.next_action = Some(next.command.clone());
                state.stage = QuestStage::Active;
            } else if state.objectives.iter().all(|item| {
                matches!(
                    item.status,
                    ObjectiveStatus::Completed | ObjectiveStatus::Skipped
                )
            }) {
                state.next_action = None;
                state.stage = QuestStage::Complete;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StoreMode {
    Create,
    Existing,
}

async fn execute(command: QuestCommand, root: PathBuf, run_id: &str) -> Result<QuestRun> {
    let mode = if matches!(command, QuestCommand::Start { .. }) {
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

    if matches!(command, QuestCommand::Status { .. }) {
        return read_state(client.get_orchestration_status(run_id).await?)?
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
    let payload = serde_json::to_string(&Request {
        receipt: receipt.to_owned(),
        decision,
    })?;
    client
        .enqueue_event(run_id, DECISIONS, payload)
        .await
        .context("cannot send decision to quest run")
}

async fn wait_for_receipt(client: &Client, run_id: &str, receipt: &str) -> Result<QuestRun> {
    tokio::select! {
        biased;
        reply = client.wait_for_kv_value_typed::<Option<String>>(run_id, receipt, WAIT_TIMEOUT) => {
            if let Some(rejected) = reply? {
                bail!("{rejected}");
            }
            read_state(client.get_orchestration_status(run_id).await?)?
                .context("missing quest state after receipt")
        }
        done = client.wait_for_orchestration(run_id, WAIT_TIMEOUT) => {
            read_state(done?)?.context("missing completed quest")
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

fn read_state(status: OrchestrationStatus) -> Result<Option<QuestRun>> {
    match status {
        OrchestrationStatus::Failed { details, .. } => {
            bail!("quest workflow failed: {details:?}")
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
        .context("cannot find the user state directory for quest runs")?;
    let namespace = Sha256::digest(root.as_os_str().as_encoded_bytes());
    let runs = state.join("xpd/quests").join(format!("{namespace:x}"));
    if mode == StoreMode::Create {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.recursive(true).create(&runs)?;
    }
    let path = runs.join(format!("{run}.sqlite"));
    ensure!(
        !path.is_symlink(),
        "invalid quest database {}",
        path.display()
    );
    ensure!(
        mode == StoreMode::Create || path.is_file(),
        "unknown quest {run}"
    );
    Ok(path)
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
