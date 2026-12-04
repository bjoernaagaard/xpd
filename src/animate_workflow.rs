//! A local Duroxide instance owns one animation from its first preview to its approved final.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Output};
use std::sync::Arc;
use std::time::Duration;
use std::{env, fs};

use crate::rusqlite_provider::RusqliteProvider;
use anyhow::{Context, Result, ensure};
use clap::{Args, Subcommand};
use duroxide::providers::Provider;
use duroxide::runtime::Runtime;
use duroxide::runtime::registry::{ActivityRegistry, OrchestrationRegistry};
use duroxide::{Client, EventKind, OrchestrationContext};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::animate::runner;
use crate::ledger::durable;

const ORCHESTRATION: &str = "xpd.animate.workflow";
const RENDER: &str = "xpd.animate.render";
const DECISIONS: &str = "xpd.animate.decisions";

#[derive(Clone, Debug, Args, Serialize, Deserialize)]
pub(crate) struct SceneFiles {
    /// Project-relative `ManimGX` scene file.
    file: PathBuf,
    /// Scene class to render.
    scene: String,
    /// Additional project-relative file to freeze with the scene.
    #[arg(long = "asset")]
    assets: Vec<PathBuf>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum Workflow {
    /// Freeze a scene and render the first preview of a durable animation.
    Start {
        #[command(flatten)]
        source: SceneFiles,
        #[arg(long)]
        json: bool,
    },
    /// Freeze the edited scene and render a new preview, retaining the review note.
    Revise {
        run: Uuid,
        #[arg(long)]
        revision: usize,
        #[arg(long)]
        note: String,
        #[arg(long)]
        json: bool,
    },
    /// Approve a reviewed revision and render its frozen source at final quality.
    Approve {
        run: Uuid,
        #[arg(long)]
        revision: usize,
        #[arg(long)]
        json: bool,
    },
    /// Show the animation stage, revision history and artifacts.
    Status {
        run: Uuid,
        #[arg(long)]
        json: bool,
    },
    /// Recover an interrupted render or retry a failed render using its frozen inputs.
    Resume {
        run: Uuid,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SavedScene {
    revision: usize,
    snapshot: String,
    note: Option<String>,
    preview: Option<Value>,
    error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Stage {
    Previewing,
    PreviewFailed,
    Review,
    Finalizing,
    FinalFailed,
    Complete,
}

#[derive(Debug, Serialize, Deserialize)]
struct AnimationRun {
    run: String,
    source: SceneFiles,
    revision: usize,
    stage: Stage,
    history: Vec<SavedScene>,
    approved_revision: Option<usize>,
    #[serde(rename = "final")]
    final_report: Option<Value>,
    error: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Start {
    source: SceneFiles,
    snapshot: String,
    receipt: String,
}

#[derive(Debug, Serialize, Deserialize)]
enum Decision {
    Revise {
        revision: usize,
        snapshot: String,
        note: String,
    },
    Approve {
        revision: usize,
    },
    Resume,
}

#[derive(Debug, Serialize, Deserialize)]
struct RenderInput {
    snapshot: String,
    profile: String,
    job_id: String,
}

fn print_artifacts(report: &Value) {
    for (key, label) in [
        ("video", "Video"),
        ("contact_sheet", "Storyboard"),
        ("subtitles", "Subtitles"),
        ("source", "Source"),
        ("manifest", "Manifest"),
        ("log", "Render log"),
    ] {
        if let Some(path) = report[key].as_str() {
            println!("  {label}: {path}");
        }
    }
    if let Some(layout) = report["layout_report"].as_str()
        && !layout.is_empty()
    {
        println!("  Layout: {layout}");
    }
}

impl AnimationRun {
    fn print(&self) {
        let stage = match self.stage {
            Stage::Previewing => "Rendering preview",
            Stage::PreviewFailed => "Preview failed",
            Stage::Review => "Awaiting review",
            Stage::Finalizing => "Rendering approved revision",
            Stage::FinalFailed => "Final render failed",
            Stage::Complete => "Complete",
        };
        println!(
            "Animation {} (revision {}, {stage})",
            self.run, self.revision
        );
        for revision in &self.history {
            println!("Preview for revision {}", revision.revision);
            if let Some(note) = &revision.note {
                println!("  Review note: {note}");
            }
            if let Some(error) = &revision.error {
                println!("  {error}");
            }
            if let Some(report) = &revision.preview {
                print_artifacts(report);
            }
        }
        if let Some(revision) = self.approved_revision {
            println!("Approved final for revision {revision}");
            if let Some(report) = &self.final_report {
                print_artifacts(report);
            }
            if let Some(error) = &self.error {
                println!("  {error}");
            }
        }
    }

    fn append(&mut self, snapshot: String, note: Option<String>) {
        self.revision += 1;
        self.history.push(SavedScene {
            revision: self.revision,
            snapshot,
            note,
            preview: None,
            error: None,
        });
    }

    fn check_revision(&self, revision: usize) -> Result<()> {
        ensure!(
            self.revision == revision,
            "requested revision {revision}, current revision is {}",
            self.revision
        );
        Ok(())
    }

    async fn render(&mut self, ctx: &OrchestrationContext) -> Result<()> {
        let (profile, pending, failed) = if self.approved_revision.is_some() {
            ("final", Stage::Finalizing, Stage::FinalFailed)
        } else {
            ("preview", Stage::Previewing, Stage::PreviewFailed)
        };
        self.error = None;
        self.stage = pending;
        durable::publish_workflow_state(ctx, self).map_err(anyhow::Error::msg)?;
        let revision = self
            .history
            .last_mut()
            .context("animation has no saved revision")?;
        let digest = Sha256::digest(format!("{}/{}/{profile}", self.run, revision.revision));
        let input = RenderInput {
            snapshot: revision.snapshot.clone(),
            profile: profile.into(),
            job_id: format!("{digest:x}")[..32].to_owned(),
        };
        match ctx
            .schedule_activity_typed::<_, Value>(RENDER, &input)
            .await
        {
            Ok(report) if self.approved_revision.is_some() => {
                self.final_report = Some(report);
                self.stage = Stage::Complete;
            }
            Ok(report) => {
                revision.preview = Some(report);
                revision.error = None;
                self.stage = Stage::Review;
            }
            Err(error) => {
                let error = durable::bounded_detail(error);
                self.stage = failed;
                if failed == Stage::PreviewFailed {
                    revision.error = Some(error.clone());
                }
                self.error = Some(error);
            }
        }
        Ok(())
    }

    async fn apply(&mut self, ctx: &OrchestrationContext, decision: Decision) -> Result<()> {
        match decision {
            Decision::Revise {
                revision,
                snapshot,
                note,
            } => {
                self.check_revision(revision)?;
                ensure!(
                    matches!(self.stage, Stage::Review | Stage::PreviewFailed),
                    "only an unapproved preview can be revised"
                );
                self.append(snapshot, Some(note));
            }
            Decision::Approve { revision } => {
                self.check_revision(revision)?;
                ensure!(
                    self.stage == Stage::Review,
                    "approval requires a successful preview"
                );
                self.approved_revision = Some(revision);
            }
            Decision::Resume if self.stage == Stage::Review => return Ok(()),
            Decision::Resume => {}
        }
        self.render(ctx).await
    }
}

async fn animate(ctx: OrchestrationContext, start: Start) -> Result<AnimationRun, String> {
    let mut state = AnimationRun {
        run: ctx.instance_id(),
        source: start.source,
        revision: 0,
        stage: Stage::Previewing,
        history: Vec::new(),
        approved_revision: None,
        final_report: None,
        error: None,
    };
    state.append(start.snapshot, None);
    state.render(&ctx).await.map_err(|e| e.to_string())?;
    durable::run_workflow_decision_loop(
        &ctx,
        DECISIONS,
        start.receipt,
        &mut state,
        |current| current.stage == Stage::Complete,
        async |ctx, state: &mut AnimationRun, decision: Decision| state.apply(ctx, decision).await,
    )
    .await?;
    Ok(state)
}

fn decode_output<T: DeserializeOwned>(output: &Output) -> Result<T> {
    ensure!(
        output.status.success(),
        "animation renderer failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    serde_json::from_slice(&output.stdout).context("invalid animation renderer response")
}

#[derive(Deserialize)]
struct Frozen {
    snapshot: String,
}

impl SceneFiles {
    /// Fails before any workflow state is written when the scene file, its scene class or an
    /// asset is missing, so a run never starts on a scene that cannot render.
    fn preflight(&self) -> Result<()> {
        ensure!(
            self.file != Path::new("-"),
            "a revisable animation needs a project-relative scene file"
        );
        let text = fs::read_to_string(&self.file)
            .with_context(|| format!("cannot read the scene file {}", self.file.display()))?;
        let class = regex::Regex::new(&format!(
            r"(?m)^\s*class\s+{}\b",
            regex::escape(&self.scene)
        ))?;
        ensure!(
            class.is_match(&text),
            "{} defines no class {}",
            self.file.display(),
            self.scene
        );
        for asset in &self.assets {
            ensure!(
                asset.is_file(),
                "the asset {} does not exist",
                asset.display()
            );
        }
        Ok(())
    }

    fn snapshot(&self) -> Result<String> {
        ensure!(
            self.file != Path::new("-"),
            "a revisable animation needs a project-relative scene file"
        );
        let mut command = runner()?;
        command.arg("snapshot");
        for asset in &self.assets {
            command.arg("--asset").arg(asset);
        }
        let output = command
            .arg("--")
            .arg(&self.file)
            .arg(&self.scene)
            .output()?;
        Ok(decode_output::<Frozen>(&output)?.snapshot)
    }
}

/// Fails when the frozen scene that a render of `revision` reads is gone from the project, as
/// when its `.xpd-animate` folder was deleted after the revision was saved.
fn check_frozen(revision: &SavedScene) -> Result<()> {
    let frozen = Path::new(".xpd-animate/snapshots").join(&revision.snapshot);
    ensure!(
        revision.snapshot.chars().all(|c| c.is_ascii_hexdigit()) && frozen.is_file(),
        "the frozen scene of revision {} is gone ({}). Start a new animation with `xpd animate start`",
        revision.revision,
        frozen.display()
    );
    Ok(())
}

fn render_command(input: &RenderInput) -> Result<Command> {
    let mut command = runner()?;
    command.args([
        "render-snapshot",
        &input.snapshot,
        &input.job_id,
        &input.profile,
    ]);
    Ok(command)
}

/// Adds the revisions that a run recorded before its state kept every revision. Such a run
/// kept only its latest revision, so the earlier ones are in the mirrored statuses of its
/// history. A status that does not parse as a whole run, such as the pointer of a paged one,
/// holds none of them.
async fn with_earlier_revisions(
    provider: &RusqliteProvider,
    mut state: AnimationRun,
) -> Result<AnimationRun> {
    if state
        .history
        .first()
        .is_none_or(|scene| scene.revision <= 1)
    {
        return Ok(state);
    }
    let mut revisions = BTreeMap::new();
    for event in provider.read(&state.run).await? {
        if let EventKind::CustomStatusUpdated {
            status: Some(status),
        } = event.kind
            && let Ok(saved) = serde_json::from_str::<AnimationRun>(&status)
            && saved.revision < state.revision
        {
            for scene in saved.history {
                revisions.insert(scene.revision, scene);
            }
        }
    }
    for scene in state.history {
        revisions.insert(scene.revision, scene);
    }
    state.history = revisions.into_values().collect();
    Ok(state)
}

async fn wait_for_receipt(
    client: &Client,
    run: &str,
    receipt: &str,
    command: &Workflow,
) -> Result<AnimationRun> {
    let state: AnimationRun = durable::wait_for_workflow_receipt(
        client,
        run,
        receipt,
        Duration::from_secs(3600),
        "animation",
        "animation",
    )
    .await?;
    if state.stage == Stage::Complete {
        ensure!(
            !matches!(command, Workflow::Revise { .. }),
            "an approved animation cannot be revised"
        );
        if let Workflow::Approve { revision, .. } = command {
            state.check_revision(*revision)?;
        }
    }
    Ok(state)
}

async fn worker(provider: Arc<RusqliteProvider>) -> Arc<Runtime> {
    durable::init_workflow_tracing("warn");
    let activities = ActivityRegistry::builder()
        .register_typed(RENDER, |_, input: RenderInput| async move {
            let command = render_command(&input).map_err(|e| e.to_string())?;
            let output = tokio::process::Command::from(command)
                .kill_on_drop(true)
                .output()
                .await
                .map_err(|e| e.to_string())?;
            decode_output::<Value>(&output).map_err(|e| e.to_string())
        })
        .build();
    let orchestrations = OrchestrationRegistry::builder()
        .register_typed(ORCHESTRATION, animate)
        .build();
    Runtime::start_with_store(provider, activities, orchestrations).await
}

async fn read_state(client: &Client, run: &str) -> Result<Option<AnimationRun>> {
    durable::read_mirrored_workflow_state(client, run, None, "animation").await
}

/// The folder under the user state directory that holds every project's animation runs.
const STORE_SUBDIR: &str = "xpd/animate";

fn store_path(run: &str, action: &Workflow) -> Result<PathBuf> {
    let mode = if matches!(action, Workflow::Start { .. }) {
        durable::LocalStoreMode::Create
    } else {
        durable::LocalStoreMode::Existing
    };
    let project = env::current_dir()?.canonicalize()?;
    durable::local_run_store_path(
        &project,
        STORE_SUBDIR,
        run,
        mode,
        "animation",
        "animation run",
    )
}

/// One animation of this project that has a preview or a final render still to settle.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct OpenAnimation {
    pub(crate) run: String,
    pub(crate) file: String,
    pub(crate) scene: String,
    pub(crate) revision: usize,
    pub(crate) stage: String,
    /// The command that moves this animation forward.
    pub(crate) next: String,
}

impl AnimationRun {
    /// This run as an open animation, or `None` once its final render is complete.
    fn open(&self) -> Option<OpenAnimation> {
        let (stage, next) = match self.stage {
            Stage::Complete => return None,
            Stage::Review => (
                "awaiting review",
                format!("xpd animate status {}", self.run),
            ),
            Stage::Previewing => (
                "rendering preview",
                format!("xpd animate resume {}", self.run),
            ),
            Stage::PreviewFailed => ("preview failed", format!("xpd animate resume {}", self.run)),
            Stage::Finalizing => (
                "rendering approved revision",
                format!("xpd animate resume {}", self.run),
            ),
            Stage::FinalFailed => (
                "final render failed",
                format!("xpd animate resume {}", self.run),
            ),
        };
        Some(OpenAnimation {
            run: self.run.clone(),
            file: self.source.file.display().to_string(),
            scene: self.source.scene.clone(),
            revision: self.revision,
            stage: stage.to_owned(),
            next,
        })
    }
}

/// Animations started in `project` that have not reached a complete final render, oldest run id
/// first. A run database that cannot be read is left out, so a damaged run never blocks the scan.
pub(crate) fn open_animations(project: &Path) -> Result<Vec<OpenAnimation>> {
    let runs = durable::local_run_store_dir(project, STORE_SUBDIR, "animation")?;
    let Ok(entries) = fs::read_dir(&runs) else {
        return Ok(Vec::new());
    };
    let mut stores: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "sqlite") && path.is_file())
        .collect();
    if stores.is_empty() {
        return Ok(Vec::new());
    }
    stores.sort();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    Ok(runtime.block_on(async {
        let mut open = Vec::new();
        for store in stores {
            if let Ok(Some(animation)) = read_open_animation(project, &store).await {
                open.push(animation);
            }
        }
        open
    }))
}

async fn read_open_animation(project: &Path, store: &Path) -> Result<Option<OpenAnimation>> {
    let run = store
        .file_stem()
        .and_then(|stem| stem.to_str())
        .context("the animation state path must be UTF-8")?;
    let (_, _, client) = durable::open_local_workflow_store(
        project,
        STORE_SUBDIR,
        run,
        durable::LocalStoreMode::Existing,
        "animation",
        "animation run",
    )
    .await?;
    let state = read_state(&client, run).await?;
    Ok(state.as_ref().and_then(AnimationRun::open))
}

impl Workflow {
    pub(crate) fn run(self) -> Result<ExitCode> {
        let (run, json) = match &self {
            Self::Start { json, .. } => (Uuid::new_v4(), *json),
            Self::Revise { run, json, .. }
            | Self::Approve { run, json, .. }
            | Self::Status { run, json }
            | Self::Resume { run, json } => (*run, *json),
        };
        let run = run.simple().to_string();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let observing = matches!(self, Self::Status { .. });
        let state = runtime.block_on(self.execute(&run))?;
        if json {
            println!("{}", serde_json::to_string(&state)?);
        } else {
            state.print();
        }
        Ok(if !observing && state.error.is_some() {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        })
    }

    async fn execute(self, run: &str) -> Result<AnimationRun> {
        let starting = matches!(self, Self::Start { .. });
        let frozen = match &self {
            Self::Start { source, .. } => {
                source.preflight()?;
                Some(source.snapshot()?)
            }
            _ => None,
        };
        let path = store_path(run, &self)?;
        let _writer = if matches!(self, Self::Status { .. }) {
            None
        } else {
            let file = fs::File::options()
                .create(true)
                .truncate(false)
                .write(true)
                .open(path.with_extension("lock"))?;
            file.try_lock()
                .with_context(|| format!("another command is changing animation {run}"))?;
            Some(file)
        };
        let mode = if starting {
            durable::LocalStoreMode::Create
        } else {
            durable::LocalStoreMode::Existing
        };
        let project = env::current_dir()?.canonicalize()?;
        let (_, provider, client) = durable::open_local_workflow_store(
            &project,
            STORE_SUBDIR,
            run,
            mode,
            "animation",
            "animation run",
        )
        .await?;
        let state = read_state(&client, run).await?;
        if matches!(self, Self::Status { .. }) {
            return with_earlier_revisions(
                &provider,
                state.context("animation start is queued; run resume to advance it")?,
            )
            .await;
        }
        if let Some(state) = state.as_ref() {
            match &self {
                Self::Revise { revision, .. } | Self::Approve { revision, .. } => {
                    state.check_revision(*revision)?;
                }
                _ => {}
            }
        }
        if state.as_ref().is_some_and(|s| s.stage == Stage::Complete) {
            ensure!(
                !matches!(self, Self::Revise { .. }),
                "an approved animation cannot be revised"
            );
            return with_earlier_revisions(
                &provider,
                state.context("missing completed animation")?,
            )
            .await;
        }
        let receipt = Uuid::new_v4().simple().to_string();
        self.submit(&client, run, &receipt, frozen, state.as_ref())
            .await?;
        let runtime = worker(Arc::clone(&provider)).await;
        let result = wait_for_receipt(&client, run, &receipt, &self).await;
        runtime.shutdown(Some(1000)).await;
        let state = result.with_context(|| format!("animation run {run}"))?;
        with_earlier_revisions(&provider, state).await
    }

    async fn submit(
        &self,
        client: &Client,
        run: &str,
        receipt: &str,
        frozen: Option<String>,
        state: Option<&AnimationRun>,
    ) -> Result<()> {
        match self {
            Self::Start { source, .. } => {
                let snapshot = frozen.context("missing initial scene snapshot")?;
                client
                    .start_orchestration_typed(
                        run,
                        ORCHESTRATION,
                        &Start {
                            source: source.clone(),
                            snapshot,
                            receipt: receipt.to_owned(),
                        },
                    )
                    .await?;
                eprintln!("Animation run {run}");
            }
            action => {
                let decision = match action {
                    Self::Revise { revision, note, .. } => {
                        ensure!(!note.trim().is_empty(), "a revision needs a review note");
                        let state = state.context("the first preview is pending")?;
                        ensure!(
                            matches!(state.stage, Stage::Review | Stage::PreviewFailed),
                            "only an unapproved preview can be revised"
                        );
                        state.source.preflight()?;
                        Decision::Revise {
                            revision: *revision,
                            snapshot: state.source.snapshot()?,
                            note: note.clone(),
                        }
                    }
                    Self::Approve { revision, .. } => {
                        let state = state
                            .filter(|s| s.stage == Stage::Review)
                            .context("approval requires a successful preview awaiting review")?;
                        if let Some(current) = state.history.last() {
                            check_frozen(current)?;
                        }
                        Decision::Approve {
                            revision: *revision,
                        }
                    }
                    Self::Resume { .. } => {
                        if let Some(current) = state
                            .filter(|s| s.stage != Stage::Review)
                            .and_then(|s| s.history.last())
                        {
                            check_frozen(current)?;
                        }
                        Decision::Resume
                    }
                    _ => unreachable!("start and status are handled separately"),
                };
                durable::enqueue_workflow_decision(
                    client,
                    run,
                    DECISIONS,
                    receipt,
                    decision,
                    "animation",
                )
                .await?;
            }
        }
        Ok(())
    }
}
