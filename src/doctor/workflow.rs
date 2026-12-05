//! Pure deterministic Duroxide workflow (`xpd.doctor.workflow`) stored in `<git-common-dir>/xpd-ledger.sqlite`.

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use duroxide::runtime::Runtime;
use duroxide::runtime::registry::{ActivityRegistry, OrchestrationRegistry};
use duroxide::{Client, OrchestrationContext, OrchestrationStatus};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::ledger::durable::{
    self, LazyTokio, ProviderConfig, enqueue_workflow_decision, open_sqlite_store,
    publish_workflow_state, read_mirrored_workflow_state, run_workflow_decision_loop,
    wait_for_workflow_receipt,
};
use crate::rusqlite_provider::RusqliteProvider;

use super::config::{Overlay, Waiver};
use super::planner::{DoctorPlan, DriftSeverity, PlanRequest, compute_plan};
use super::verify::{ProbeMode, ScratchDir, find_executable, run_live_probes, run_ty_config_probe};

/// Registered Duroxide orchestration name for durable `xpd doctor` runs.
pub const ORCHESTRATION: &str = "xpd.doctor.workflow";
const DECISIONS: &str = "xpd.doctor.decisions";
const ACT_SNAPSHOT: &str = "xpd.doctor.snapshot";
const ACT_WRITE_FILES: &str = "xpd.doctor.write_files";
const ACT_REFRESH_LOCKS: &str = "xpd.doctor.refresh_locks";
const ACT_VERIFY: &str = "xpd.doctor.verify";
const ACT_ROLLBACK: &str = "xpd.doctor.rollback";
const WAIT_TIMEOUT: Duration = Duration::from_secs(300);
/// Root lockfile snapshotted before `ACT_REFRESH_LOCKS` and restored or removed on rollback.
const LOCK_FILE: &str = "uv.lock";

/// Execution mode for starting a durable doctor workflow instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkflowMode {
    /// Plan, write files, refresh locks, verify convergence, and rollback automatically on failure.
    ApplyOnce,
    /// Plan and wait for interactive `waive`, `apply`, or `resume` decisions.
    Interactive,
}

/// Lifecycle stage of a durable `xpd.doctor.workflow` run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DoctorStage {
    Planned,
    Applying,
    Locking,
    Verifying,
    Completed,
    RolledBack,
    Failed,
}

/// Serialized durable state mirrored to Duroxide custom status and KV pages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorRunState {
    pub instance_id: String,
    pub generation: u64,
    pub stage: DoctorStage,
    pub overlays: BTreeSet<Overlay>,
    pub waivers: Vec<Waiver>,
    pub changes_planned: usize,
    pub managed_files: Vec<String>,
    pub snapshot_hashes: BTreeMap<String, Option<String>>,
    pub error: Option<String>,
}

/// Read-only rollup of durable doctor state and waiver debt for `xpd audit` and `xpd quest`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DoctorDebtSummary {
    pub status: String,
    pub generation: u64,
    pub accepted_waivers: usize,
    pub new_accepted_waivers: usize,
    pub stage: Option<DoctorStage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StartInput {
    instance_id: String,
    generation: u64,
    mode: WorkflowMode,
    extra_overlays: Vec<Overlay>,
    add_waiver: Option<Waiver>,
    receipt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
enum DoctorDecision {
    Waive { waiver: Waiver },
    Apply { extra_overlays: Vec<Overlay> },
    Resume,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SnapshotInput {
    extra_overlays: Vec<Overlay>,
    add_waiver: Option<Waiver>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SnapshotOutput {
    overlays: BTreeSet<Overlay>,
    waivers: Vec<Waiver>,
    files_before: BTreeMap<String, Option<String>>,
    files_after: BTreeMap<String, String>,
    snapshot_hashes: BTreeMap<String, Option<String>>,
    changes_planned: usize,
    blocking_conflicts: Vec<String>,
    needs_lock_refresh: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WriteFilesInput {
    files: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RollbackInput {
    files_before: BTreeMap<String, Option<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct VerifyInput {
    extra_overlays: Vec<Overlay>,
}

/// Resolves `<git-common-dir>/xpd-ledger.sqlite` and a deterministic worktree namespace for `root`.
///
/// # Errors
///
/// Returns an error if canonicalizing `root` fails.
pub fn resolve_store_location(root: &Path) -> Result<(PathBuf, String)> {
    let canonical = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    if let (Some(common), Some(git_dir)) = (
        git_path(&canonical, "--git-common-dir"),
        git_path(&canonical, "--absolute-git-dir"),
    ) {
        let ProviderConfig::Sqlite { db_path } = ProviderConfig::for_repository(&common);
        let mut hasher = Sha256::new();
        hasher.update(git_dir.to_string_lossy().as_bytes());
        let digest = format!("{:x}", hasher.finalize());
        return Ok((db_path, digest[..12].to_owned()));
    }
    let db_path = canonical.join(".xpd-doctor.sqlite");
    let mut hasher = Sha256::new();
    hasher.update(canonical.to_string_lossy().as_bytes());
    let digest = format!("{:x}", hasher.finalize());
    Ok((db_path, digest[..12].to_owned()))
}

/// Formats the deterministic Duroxide instance identifier for `namespace` and `generation`.
pub fn doctor_instance_id(namespace: &str, generation: u64) -> String {
    format!("{namespace}::doctor::{generation}")
}

/// Reads durable doctor status and waiver debt without ever creating `<git-common-dir>/xpd-ledger.sqlite`.
///
/// # Errors
///
/// Returns an error if an existing SQLite store cannot be opened or decoded.
pub fn read_doctor_debt(root: &Path) -> Result<Option<DoctorDebtSummary>> {
    let (db_path, namespace) = resolve_store_location(root)?;
    if !db_path.is_file() {
        return Ok(None);
    }
    let mut rt = LazyTokio::new();
    rt.block_on(read_doctor_debt_async(&db_path, &namespace))?
}

async fn read_doctor_debt_async(
    db_path: &Path,
    namespace: &str,
) -> Result<Option<DoctorDebtSummary>> {
    let provider = open_sqlite_store(db_path).await?;
    let client = Client::new(Arc::<RusqliteProvider>::clone(&provider));

    let mut runs: Vec<(u64, OrchestrationStatus, DoctorRunState)> = Vec::new();
    for generation in 0_u64.. {
        let id = doctor_instance_id(namespace, generation);
        let status = client.get_orchestration_status(&id).await?;
        if matches!(status, OrchestrationStatus::NotFound) {
            break;
        }
        if let Some(state) = read_mirrored_workflow_state::<DoctorRunState>(
            &client,
            &id,
            Some(status.clone()),
            "doctor",
        )
        .await?
        {
            runs.push((generation, status, state));
        }
    }
    let Some((generation, status, latest)) = runs.last() else {
        return Ok(None);
    };
    let prev_waivers: BTreeSet<String> = runs
        .iter()
        .rev()
        .skip(1)
        .find_map(|(_, st, run)| {
            matches!(st, OrchestrationStatus::Completed { .. })
                .then(|| run.waivers.iter().map(|w| w.id.clone()).collect())
        })
        .unwrap_or_default();
    let current_waivers: BTreeSet<String> = latest.waivers.iter().map(|w| w.id.clone()).collect();
    let new_accepted_waivers = current_waivers.difference(&prev_waivers).count();
    let status_label = match status {
        OrchestrationStatus::Completed { .. } => "completed",
        OrchestrationStatus::Failed { .. } => "failed",
        _ => "running",
    }
    .to_owned();

    Ok(Some(DoctorDebtSummary {
        status: status_label,
        generation: *generation,
        accepted_waivers: latest.waivers.len(),
        new_accepted_waivers,
        stage: Some(latest.stage),
    }))
}

/// Runs one-shot durable apply (`xpd doctor --apply`) backed by Duroxide snapshot, lock refresh, verify, and rollback.
///
/// # Errors
///
/// Returns an error if the store cannot be opened or the durable workflow fails or rolls back.
pub fn run_apply(root: &Path, extra_overlays: Vec<Overlay>) -> Result<DoctorRunState> {
    let mut rt = LazyTokio::new();
    rt.block_on(run_start_async(
        root.to_path_buf(),
        WorkflowMode::ApplyOnce,
        extra_overlays,
        None,
    ))?
}

/// Starts an interactive durable doctor workflow (`xpd doctor start`) waiting for `waive`/`apply`/`resume`.
///
/// # Errors
///
/// Returns an error if the store cannot be opened or snapshot initialization fails.
pub fn run_start(root: &Path, extra_overlays: Vec<Overlay>) -> Result<DoctorRunState> {
    let mut rt = LazyTokio::new();
    rt.block_on(run_start_async(
        root.to_path_buf(),
        WorkflowMode::Interactive,
        extra_overlays,
        None,
    ))?
}

/// Records a durable waiver into `[tool.xpd.doctor]` and `<git-common-dir>/xpd-ledger.sqlite`.
///
/// # Errors
///
/// Returns an error if the waiver is invalid or the workflow rejects it.
pub fn run_waive(
    root: &Path,
    waiver: Waiver,
    extra_overlays: Vec<Overlay>,
) -> Result<DoctorRunState> {
    waiver.validate()?;
    let mut rt = LazyTokio::new();
    rt.block_on(run_waive_async(root.to_path_buf(), waiver, extra_overlays))?
}

/// Resumes the latest incomplete durable doctor workflow (`xpd doctor resume`).
///
/// # Errors
///
/// Returns an error if no doctor workflow exists or replay/resume fails.
pub fn run_resume(root: &Path) -> Result<DoctorRunState> {
    let mut rt = LazyTokio::new();
    rt.block_on(run_resume_async(root.to_path_buf()))?
}

/// Reads the latest durable doctor workflow state (`xpd doctor status`) without creating the SQLite store.
///
/// # Errors
///
/// Returns an error if an existing SQLite store cannot be read.
pub fn run_status(root: &Path) -> Result<Option<DoctorRunState>> {
    let (db_path, namespace) = resolve_store_location(root)?;
    if !db_path.is_file() {
        return Ok(None);
    }
    let mut rt = LazyTokio::new();
    rt.block_on(read_latest_state_async(&db_path, &namespace))?
}

async fn read_latest_state_async(
    db_path: &Path,
    namespace: &str,
) -> Result<Option<DoctorRunState>> {
    let provider = open_sqlite_store(db_path).await?;
    let client = Client::new(Arc::<RusqliteProvider>::clone(&provider));
    let mut latest = None;
    for generation in 0_u64.. {
        let id = doctor_instance_id(namespace, generation);
        let status = client.get_orchestration_status(&id).await?;
        if matches!(status, OrchestrationStatus::NotFound) {
            break;
        }
        latest = read_mirrored_workflow_state(&client, &id, Some(status), "doctor").await?;
    }
    Ok(latest)
}

async fn run_start_async(
    root: PathBuf,
    mode: WorkflowMode,
    extra_overlays: Vec<Overlay>,
    add_waiver: Option<Waiver>,
) -> Result<DoctorRunState> {
    let (db_path, namespace) = resolve_store_location(&root)?;
    let provider = open_sqlite_store(&db_path).await?;
    let client = Client::new(Arc::<RusqliteProvider>::clone(&provider));
    let generation = next_generation(&client, &namespace).await?;
    let instance_id = doctor_instance_id(&namespace, generation);
    let worker = start_worker(Arc::clone(&provider), Arc::from(root.as_path())).await;
    let receipt = Uuid::new_v4().simple().to_string();

    let result = async {
        client
            .start_orchestration_typed(
                &instance_id,
                ORCHESTRATION,
                &StartInput {
                    instance_id: instance_id.clone(),
                    generation,
                    mode,
                    extra_overlays,
                    add_waiver,
                    receipt: receipt.clone(),
                },
            )
            .await?;
        wait_for_workflow_receipt::<DoctorRunState>(
            &client,
            &instance_id,
            &receipt,
            WAIT_TIMEOUT,
            "doctor",
            "doctor run",
        )
        .await
    }
    .await;
    worker.shutdown(None).await;
    result
}

async fn run_waive_async(
    root: PathBuf,
    waiver: Waiver,
    extra_overlays: Vec<Overlay>,
) -> Result<DoctorRunState> {
    let (db_path, namespace) = resolve_store_location(&root)?;
    let provider = open_sqlite_store(&db_path).await?;
    let client = Client::new(Arc::<RusqliteProvider>::clone(&provider));
    if let Some((instance_id, OrchestrationStatus::Running { .. })) =
        latest_generation(&client, &namespace).await?
    {
        let worker = start_worker(Arc::clone(&provider), Arc::from(root.as_path())).await;
        let receipt = Uuid::new_v4().simple().to_string();
        let result = async {
            enqueue_workflow_decision(
                &client,
                &instance_id,
                DECISIONS,
                &receipt,
                DoctorDecision::Waive { waiver },
                "doctor",
            )
            .await?;
            wait_for_workflow_receipt::<DoctorRunState>(
                &client,
                &instance_id,
                &receipt,
                WAIT_TIMEOUT,
                "doctor",
                "doctor run",
            )
            .await
        }
        .await;
        worker.shutdown(None).await;
        return result;
    }
    run_start_async(
        root,
        WorkflowMode::Interactive,
        extra_overlays,
        Some(waiver),
    )
    .await
}

async fn run_resume_async(root: PathBuf) -> Result<DoctorRunState> {
    let (db_path, namespace) = resolve_store_location(&root)?;
    ensure!(
        db_path.is_file(),
        "no doctor workflow store found at {}",
        db_path.display()
    );
    let provider = open_sqlite_store(&db_path).await?;
    let client = Client::new(Arc::<RusqliteProvider>::clone(&provider));
    let Some((instance_id, status)) = latest_generation(&client, &namespace).await? else {
        bail!("no doctor workflow instance exists for this worktree");
    };
    if matches!(status, OrchestrationStatus::Completed { .. }) {
        return read_mirrored_workflow_state(&client, &instance_id, Some(status), "doctor")
            .await?
            .context("missing completed doctor workflow state");
    }
    let worker = start_worker(Arc::clone(&provider), Arc::from(root.as_path())).await;
    let receipt = Uuid::new_v4().simple().to_string();
    let result = async {
        enqueue_workflow_decision(
            &client,
            &instance_id,
            DECISIONS,
            &receipt,
            DoctorDecision::Resume,
            "doctor",
        )
        .await?;
        wait_for_workflow_receipt::<DoctorRunState>(
            &client,
            &instance_id,
            &receipt,
            WAIT_TIMEOUT,
            "doctor",
            "doctor run",
        )
        .await
    }
    .await;
    worker.shutdown(None).await;
    result
}

async fn latest_generation(
    client: &Client,
    namespace: &str,
) -> Result<Option<(String, OrchestrationStatus)>> {
    let mut found = None;
    for generation in 0_u64.. {
        let id = doctor_instance_id(namespace, generation);
        let status = client.get_orchestration_status(&id).await?;
        if matches!(status, OrchestrationStatus::NotFound) {
            break;
        }
        found = Some((id, status));
    }
    Ok(found)
}

async fn next_generation(client: &Client, namespace: &str) -> Result<u64> {
    for generation in 0_u64.. {
        let id = doctor_instance_id(namespace, generation);
        if matches!(
            client.get_orchestration_status(&id).await?,
            OrchestrationStatus::NotFound
        ) {
            return Ok(generation);
        }
    }
    bail!("doctor workflow generation counter exhausted")
}

async fn start_worker(provider: Arc<RusqliteProvider>, root: Arc<Path>) -> Arc<Runtime> {
    durable::init_workflow_tracing("error");
    let orchestrations = OrchestrationRegistry::builder()
        .register_typed(ORCHESTRATION, doctor_orchestration)
        .build();

    let r_snap = Arc::clone(&root);
    let r_write = Arc::clone(&root);
    let r_lock = Arc::clone(&root);
    let r_verify = Arc::clone(&root);
    let r_rollback = Arc::clone(&root);

    let activities = ActivityRegistry::builder()
        .register_typed(ACT_SNAPSHOT, move |_ctx, input: SnapshotInput| {
            let root = Arc::clone(&r_snap);
            async move { act_snapshot(&root, input).map_err(|err| format!("{err:#}")) }
        })
        .register_typed(ACT_WRITE_FILES, move |_ctx, input: WriteFilesInput| {
            let root = Arc::clone(&r_write);
            async move { act_write_files(&root, input).map_err(|err| format!("{err:#}")) }
        })
        .register_typed(ACT_REFRESH_LOCKS, move |_ctx, (): ()| {
            let root = Arc::clone(&r_lock);
            async move { act_refresh_locks(&root).map_err(|err| format!("{err:#}")) }
        })
        .register_typed(ACT_VERIFY, move |_ctx, input: VerifyInput| {
            let root = Arc::clone(&r_verify);
            async move { act_verify(&root, input).map_err(|err| format!("{err:#}")) }
        })
        .register_typed(ACT_ROLLBACK, move |_ctx, input: RollbackInput| {
            let root = Arc::clone(&r_rollback);
            async move { act_rollback(&root, input).map_err(|err| format!("{err:#}")) }
        })
        .build();

    Runtime::start_with_store(provider, activities, orchestrations).await
}

async fn doctor_orchestration(
    ctx: OrchestrationContext,
    input: StartInput,
) -> std::result::Result<String, String> {
    let snap: SnapshotOutput = ctx
        .schedule_activity_typed(
            ACT_SNAPSHOT,
            &SnapshotInput {
                extra_overlays: input.extra_overlays.clone(),
                add_waiver: input.add_waiver.clone(),
            },
        )
        .await?;

    let mut state = DoctorRunState {
        instance_id: input.instance_id.clone(),
        generation: input.generation,
        stage: DoctorStage::Planned,
        overlays: snap.overlays.clone(),
        waivers: snap.waivers.clone(),
        changes_planned: snap.changes_planned,
        managed_files: snap.files_after.keys().cloned().collect(),
        snapshot_hashes: snap.snapshot_hashes.clone(),
        error: None,
    };

    if input.add_waiver.is_some() {
        ctx.schedule_activity_typed::<_, ()>(
            ACT_WRITE_FILES,
            &WriteFilesInput {
                files: snap.files_after.clone(),
            },
        )
        .await?;
    }

    if input.mode == WorkflowMode::ApplyOnce {
        execute_apply_pipeline(&ctx, &mut state, snap, input.extra_overlays).await?;
        publish_workflow_state(&ctx, &state)?;
        ctx.set_kv_value_typed(&input.receipt, &Option::<String>::None);
        return serde_json::to_string(&state).map_err(|err| err.to_string());
    }

    run_workflow_decision_loop(
        &ctx,
        DECISIONS,
        input.receipt,
        &mut state,
        |s| {
            matches!(
                s.stage,
                DoctorStage::Completed | DoctorStage::RolledBack | DoctorStage::Failed
            )
        },
        apply_doctor_decision,
    )
    .await?;

    serde_json::to_string(&state).map_err(|err| err.to_string())
}

async fn apply_doctor_decision(
    ctx: &OrchestrationContext,
    state: &mut DoctorRunState,
    decision: DoctorDecision,
) -> Result<()> {
    let base_overlays: Vec<Overlay> = state.overlays.iter().copied().collect();
    match decision {
        DoctorDecision::Waive { waiver } => {
            let next_snap: SnapshotOutput = ctx
                .schedule_activity_typed(
                    ACT_SNAPSHOT,
                    &SnapshotInput {
                        extra_overlays: base_overlays,
                        add_waiver: Some(waiver),
                    },
                )
                .await
                .map_err(anyhow::Error::msg)?;
            ctx.schedule_activity_typed::<_, ()>(
                ACT_WRITE_FILES,
                &WriteFilesInput {
                    files: next_snap.files_after.clone(),
                },
            )
            .await
            .map_err(anyhow::Error::msg)?;
            state.waivers.clone_from(&next_snap.waivers);
            state.changes_planned = next_snap.changes_planned;
            state.snapshot_hashes.clone_from(&next_snap.snapshot_hashes);
        }
        DoctorDecision::Apply { extra_overlays } => {
            let next_snap: SnapshotOutput = ctx
                .schedule_activity_typed(
                    ACT_SNAPSHOT,
                    &SnapshotInput {
                        extra_overlays: extra_overlays.clone(),
                        add_waiver: None,
                    },
                )
                .await
                .map_err(anyhow::Error::msg)?;
            execute_apply_pipeline(ctx, state, next_snap, extra_overlays)
                .await
                .map_err(anyhow::Error::msg)?;
        }
        DoctorDecision::Resume => {
            let next_snap: SnapshotOutput = ctx
                .schedule_activity_typed(
                    ACT_SNAPSHOT,
                    &SnapshotInput {
                        extra_overlays: base_overlays.clone(),
                        add_waiver: None,
                    },
                )
                .await
                .map_err(anyhow::Error::msg)?;
            execute_apply_pipeline(ctx, state, next_snap, base_overlays)
                .await
                .map_err(anyhow::Error::msg)?;
        }
    }
    Ok(())
}

async fn execute_apply_pipeline(
    ctx: &OrchestrationContext,
    state: &mut DoctorRunState,
    snap: SnapshotOutput,
    extra_overlays: Vec<Overlay>,
) -> std::result::Result<(), String> {
    if !snap.blocking_conflicts.is_empty() {
        state.stage = DoctorStage::Failed;
        state.error = Some(snap.blocking_conflicts.join("; "));
        return Ok(());
    }

    state.stage = DoctorStage::Applying;
    publish_workflow_state(ctx, state)?;
    if let Err(err) = ctx
        .schedule_activity_typed::<_, ()>(
            ACT_WRITE_FILES,
            &WriteFilesInput {
                files: snap.files_after.clone(),
            },
        )
        .await
    {
        return rollback_with_error(ctx, state, snap.files_before, err).await;
    }

    if snap.needs_lock_refresh {
        state.stage = DoctorStage::Locking;
        publish_workflow_state(ctx, state)?;
        if let Err(err) = ctx
            .schedule_activity_typed::<_, ()>(ACT_REFRESH_LOCKS, &())
            .await
        {
            return rollback_with_error(ctx, state, snap.files_before, err).await;
        }
    }

    state.stage = DoctorStage::Verifying;
    publish_workflow_state(ctx, state)?;
    if let Err(err) = ctx
        .schedule_activity_typed::<_, ()>(ACT_VERIFY, &VerifyInput { extra_overlays })
        .await
    {
        return rollback_with_error(ctx, state, snap.files_before, err).await;
    }

    state.stage = DoctorStage::Completed;
    state.error = None;
    Ok(())
}

/// Restores `files_before`; a failed restore marks the run `Failed` and keeps both causes in `error`.
async fn rollback_with_error(
    ctx: &OrchestrationContext,
    state: &mut DoctorRunState,
    files_before: BTreeMap<String, Option<String>>,
    err: String,
) -> std::result::Result<(), String> {
    match ctx
        .schedule_activity_typed::<_, ()>(ACT_ROLLBACK, &RollbackInput { files_before })
        .await
    {
        Ok(()) => {
            state.stage = DoctorStage::RolledBack;
            state.error = Some(err);
        }
        Err(restore_err) => {
            state.stage = DoctorStage::Failed;
            state.error = Some(format!("{err}; rollback failed: {restore_err}"));
        }
    }
    Ok(())
}

fn act_snapshot(root: &Path, input: SnapshotInput) -> Result<SnapshotOutput> {
    let plan: DoctorPlan = compute_plan(
        root,
        &PlanRequest {
            extra_overlays: input.extra_overlays,
            add_waiver: input.add_waiver,
        },
    )?;

    let mut files_before = BTreeMap::new();
    let mut files_after = BTreeMap::new();
    let mut snapshot_hashes = BTreeMap::new();

    files_before.insert("pyproject.toml".to_owned(), plan.pyproject_before.clone());
    files_after.insert("pyproject.toml".to_owned(), plan.pyproject_after.clone());
    snapshot_hashes.insert(
        "pyproject.toml".to_owned(),
        plan.pyproject_before.as_deref().map(str_sha256),
    );

    for managed in &plan.managed_files {
        let key = managed.path.to_string_lossy().into_owned();
        files_before.insert(key.clone(), managed.before.clone());
        files_after.insert(key.clone(), managed.after.clone());
        snapshot_hashes.insert(key, managed.before.as_deref().map(str_sha256));
    }

    let blocking_conflicts = plan
        .conflicts
        .iter()
        .filter(|c| c.severity == DriftSeverity::Blocking)
        .map(|c| c.message.clone())
        .collect();

    let needs_lock_refresh = !plan.spec.packaging.tool_only_pyproject
        && (plan.pyproject_before.is_some() || root.join(LOCK_FILE).is_file());
    if needs_lock_refresh {
        let lock_path = root.join(LOCK_FILE);
        let lock_before = match fs::read_to_string(&lock_path) {
            Ok(text) => Some(text),
            Err(err) if err.kind() == ErrorKind::NotFound => None,
            Err(err) => {
                return Err(err)
                    .with_context(|| format!("cannot snapshot {}", lock_path.display()));
            }
        };
        snapshot_hashes.insert(LOCK_FILE.to_owned(), lock_before.as_deref().map(str_sha256));
        files_before.insert(LOCK_FILE.to_owned(), lock_before);
    }

    Ok(SnapshotOutput {
        overlays: plan.overlays,
        waivers: plan.waivers,
        files_before,
        files_after,
        snapshot_hashes,
        changes_planned: plan.changes.len(),
        blocking_conflicts,
        needs_lock_refresh,
    })
}

fn act_write_files(root: &Path, input: WriteFilesInput) -> Result<()> {
    for (rel, content) in input.files {
        let path = root.join(&rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!("cannot create parent directory for {}", path.display())
            })?;
        }
        fs::write(&path, content).with_context(|| format!("cannot write {}", path.display()))?;
    }
    Ok(())
}

fn act_refresh_locks(root: &Path) -> Result<()> {
    let Some(uv) = find_executable("uv", root) else {
        return Ok(());
    };
    let xdg = ScratchDir::create("lock-xdg")?;
    let mut cmd = Command::new(&uv);
    cmd.current_dir(root).arg("lock");
    for (key, _) in env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(&key);
        }
    }
    cmd.env_remove("UV_LOCKED");
    cmd.env("XDG_CONFIG_HOME", xdg.path());
    let output = cmd.output().context("cannot execute `uv lock`")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("`uv lock` failed ({}): {}", output.status, stderr.trim());
    }
    Ok(())
}

fn act_verify(root: &Path, input: VerifyInput) -> Result<()> {
    let plan = compute_plan(
        root,
        &PlanRequest {
            extra_overlays: input.extra_overlays,
            add_waiver: None,
        },
    )?;
    ensure!(
        !plan.has_blocking_drift(),
        "post-apply drift remains: {} changes, {} conflicts",
        plan.changes.len(),
        plan.conflicts.len()
    );
    let probes = run_live_probes(root, &plan.spec, ProbeMode::Offline)?;
    if let Some(first) = probes
        .findings
        .iter()
        .find(|f| f.severity == DriftSeverity::Blocking)
    {
        bail!("post-apply tool probe failed: {}", first.message);
    }
    let ty_config = run_ty_config_probe(root)?;
    if let Some(first) = ty_config
        .findings
        .iter()
        .find(|f| f.severity == DriftSeverity::Blocking)
    {
        bail!("post-apply ty config check failed: {}", first.message);
    }
    Ok(())
}

/// Restores every snapshotted file, then fails naming each path that could not be restored or removed.
fn act_rollback(root: &Path, input: RollbackInput) -> Result<()> {
    let failures: Vec<String> = input
        .files_before
        .into_iter()
        .filter_map(|(rel, before)| {
            restore_file(&root.join(rel), before)
                .err()
                .map(|err| format!("{err:#}"))
        })
        .collect();
    ensure!(
        failures.is_empty(),
        "cannot restore {} file(s): {}",
        failures.len(),
        failures.join("; ")
    );
    Ok(())
}

/// Writes the snapshotted bytes back, or removes a file that did not exist before apply.
fn restore_file(path: &Path, before: Option<String>) -> Result<()> {
    match before {
        Some(content) => {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)
                    .with_context(|| format!("cannot recreate {}", parent.display()))?;
            }
            fs::write(path, content).with_context(|| format!("cannot restore {}", path.display()))
        }
        None => match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
            Err(err) => {
                Err(err).with_context(|| format!("cannot remove newly created {}", path.display()))
            }
        },
    }
}

fn str_sha256(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    format!("{:x}", hasher.finalize())
}

fn git_path(root: &Path, flag: &str) -> Option<PathBuf> {
    let mut cmd = Command::new("git");
    cmd.current_dir(root).args(["rev-parse", flag]);
    for (key, _) in env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(&key);
        }
    }
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if raw.is_empty() {
        return None;
    }
    let path = PathBuf::from(raw);
    Some(if path.is_absolute() {
        path
    } else {
        root.join(path)
    })
}
