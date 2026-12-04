//! The adapter between a ledger run and `duroxide`.
//!
//! Everything `duroxide` knows about lives behind this module and
//! [`super::orchestration`]. A caller opens one SQLite store in the common git
//! folder, boots one embedded runtime for a mutating command, and reads
//! `status` back through a client alone. With `ledger-distributed` and
//! `XPD_LEDGER_PG_URL` set, the store is PostgreSQL instead: the CLI boots no
//! runtime, publishes its commits to the run's branches on a git remote, and
//! `xpd ledger worker` processes measure and gate in their own clones. No runtime, and no Tokio runtime,
//! exists until a caller asks for one: [`LazyTokio`] holds the runtime it
//! builds on first use and nothing else in this module builds one, so a hot
//! path that never names this module pays nothing for it.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use duroxide::providers::Provider;
use duroxide::providers::sqlite::SqliteProvider;
use duroxide::runtime::Runtime;
use duroxide::runtime::registry::{ActivityRegistry, OrchestrationRegistry};
use duroxide::{Client, OrchestrationContext, OrchestrationStatus};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};

#[cfg(feature = "ledger-distributed")]
use super::orchestration::Command;
use super::orchestration::{
    COMMAND_QUEUE, CommandEnvelope, ORCHESTRATION_NAME, PagedSnapshotPointer, Receipt,
    RunStartInput, Snapshot, bounded_detail, ledger_run, publish_mirrored_text, receipt_key,
    snapshot_digest, snapshot_page_key,
};
use super::workflow_registry::WorkflowId;

/// How often a reader reads a paged snapshot again when a command changed it mid-read.
const SNAPSHOT_READS: usize = 5;

/// The variable that names the PostgreSQL store of horizontal mode.
#[cfg(feature = "ledger-distributed")]
pub(crate) const PG_URL_VAR: &str = "XPD_LEDGER_PG_URL";
/// The variable that names the PostgreSQL schema of a repository in horizontal mode.
#[cfg(feature = "ledger-distributed")]
pub(crate) const PG_SCHEMA_VAR: &str = "XPD_LEDGER_PG_SCHEMA";
/// The variable that names the git remote that holds the branches of each run.
#[cfg(feature = "ledger-distributed")]
pub(crate) const REMOTE_VAR: &str = "XPD_LEDGER_REMOTE";

/// The store a run lives in, chosen by the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProviderConfig {
    /// Local default: `<git-common-dir>/xpd-ledger.sqlite`, shared by worktrees.
    Sqlite { db_path: PathBuf },
    /// Horizontal mode, compiled only with `ledger-distributed`. `remote` is the git remote
    /// that the CLI publishes each run's commits to, and that every worker fetches from.
    #[cfg(feature = "ledger-distributed")]
    Postgres {
        connection_url: String,
        schema: Option<String>,
        remote: String,
    },
}

impl ProviderConfig {
    /// The store of the repository whose common git folder is `git_common_dir`: PostgreSQL
    /// when `XPD_LEDGER_PG_URL` is set in a build with `ledger-distributed`, and otherwise the
    /// SQLite file in that folder.
    pub(crate) fn for_repository(git_common_dir: &Path) -> Self {
        #[cfg(feature = "ledger-distributed")]
        if let Some(connection_url) = std::env::var(PG_URL_VAR).ok().filter(|url| !url.is_empty()) {
            return Self::Postgres {
                connection_url,
                schema: std::env::var(PG_SCHEMA_VAR)
                    .ok()
                    .filter(|name| !name.is_empty()),
                remote: std::env::var(REMOTE_VAR)
                    .ok()
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| "origin".to_owned()),
            };
        }
        Self::Sqlite {
            db_path: git_common_dir.join("xpd-ledger.sqlite"),
        }
    }
}

/// Opens the store of `config`: the SQLite file, or the PostgreSQL schema, whose migrations
/// run on this first open.
pub(crate) async fn open_store(config: &ProviderConfig) -> Result<Arc<dyn Provider>> {
    match config {
        ProviderConfig::Sqlite { db_path } => Ok(open_sqlite_store(db_path).await?),
        #[cfg(feature = "ledger-distributed")]
        ProviderConfig::Postgres {
            connection_url,
            schema,
            ..
        } => open_postgres_store(connection_url, schema.as_deref()).await,
    }
}

/// Opens a PostgreSQL store, in `schema` when one is given.
#[cfg(feature = "ledger-distributed")]
pub(crate) async fn open_postgres_store(
    connection_url: &str,
    schema: Option<&str>,
) -> Result<Arc<dyn Provider>> {
    let provider = duroxide_pg::PostgresProvider::new_with_schema(connection_url, schema)
        .await
        .context("cannot open the PostgreSQL ledger store")?;
    Ok(Arc::new(provider))
}

/// The branch prefix of a run on the git remote, `xpd/<namespace>/<command>/<generation>`.
/// Its `base` branch holds the commit the run started from, `head` the commit of the last
/// command, and `fix/<id>` the commit each fix was gated at, so that every commit the run
/// names stays on the remote.
#[cfg(feature = "ledger-distributed")]
pub(crate) fn run_branch(instance_id: &str) -> String {
    format!("xpd/{}", instance_id.replace("::", "/"))
}

/// The `sqlite:` URL of a store file, created when it is missing.
pub(crate) fn sqlite_url(db_path: &Path) -> String {
    format!("sqlite:{}?mode=rwc", db_path.display())
}

/// The instance of one run. A generation keeps a restarted run apart from the
/// run it replaced, and a namespace keeps one worktree's runs apart from
/// another's in the shared store.
pub(crate) fn instance_id(namespace: &str, workflow: WorkflowId, generation: u64) -> String {
    let clean = |part: &str| {
        part.chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
                    ch
                } else {
                    '-'
                }
            })
            .collect::<String>()
    };
    format!(
        "{}::{}::{}",
        clean(namespace),
        clean(workflow.as_str()),
        generation
    )
}

/// A Tokio runtime that does not exist until it is asked for.
///
/// Building one is the only Tokio work this module ever does, and it happens
/// inside [`LazyTokio::block_on`] or [`LazyTokio::runtime`], never at
/// construction. The hook and every other hot path can hold one of these, or
/// never name it, at no cost.
pub(crate) struct LazyTokio {
    runtime: Option<tokio::runtime::Runtime>,
}

impl fmt::Debug for LazyTokio {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LazyTokio")
            .field("booted", &self.runtime.is_some())
            .finish()
    }
}

impl LazyTokio {
    pub(crate) fn new() -> Self {
        Self { runtime: None }
    }

    /// The runtime, built on this first call.
    pub(crate) fn runtime(&mut self) -> Result<&tokio::runtime::Runtime> {
        if self.runtime.is_none() {
            let built = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .context("cannot build the Tokio runtime of a ledger run")?;
            self.runtime = Some(built);
        }
        Ok(self
            .runtime
            .as_ref()
            .expect("the runtime was just built or already held"))
    }

    /// Runs `future` on the runtime, building it on this first call.
    pub(crate) fn block_on<F: std::future::Future>(&mut self, future: F) -> Result<F::Output> {
        let runtime = self.runtime()?;
        Ok(runtime.block_on(future))
    }
}

/// Opens the SQLite store of a repository. This only opens the file. No
/// runtime reads or writes it until one is booted over it.
pub(crate) async fn open_sqlite_store(db_path: &Path) -> Result<Arc<SqliteProvider>> {
    let provider = SqliteProvider::new(&sqlite_url(db_path), None)
        .await
        .with_context(|| format!("cannot open {}", db_path.display()))?;
    Ok(Arc::new(provider))
}

/// The orchestration registry: one static list, no rule or workspace loading.
pub(crate) fn orchestration_registry() -> OrchestrationRegistry {
    OrchestrationRegistry::builder()
        .register(ORCHESTRATION_NAME, |ctx, input: String| async move {
            ledger_run(ctx, input).await
        })
        .build()
}

/// Boots the embedded runtime that serves one mutating command, over the
/// store the caller opened. Activities are the caller's list, kept static.
pub(crate) async fn start_local_runtime(
    store: Arc<SqliteProvider>,
    activities: ActivityRegistry,
) -> Arc<Runtime> {
    Runtime::start_with_store(store, activities, orchestration_registry()).await
}

/// The control plane of one run: a client and the instance it speaks for.
///
/// The `Debug` view names only the instance, so no store detail leaks into a
/// log line.
pub(super) struct LedgerOrchestratorClient {
    client: Client,
    instance_id: String,
}

#[expect(
    clippy::missing_fields_in_debug,
    reason = "the client view names only its instance by design"
)]
impl fmt::Debug for LedgerOrchestratorClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LedgerOrchestratorClient")
            .field("instance_id", &self.instance_id)
            .finish()
    }
}

impl LedgerOrchestratorClient {
    pub(crate) fn new(store: Arc<dyn Provider>, instance_id: String) -> Self {
        Self::of(Client::new(store), instance_id)
    }

    /// The control plane of `instance_id` through a client that already exists, such as the
    /// one an activity gets from its context.
    pub(crate) fn of(client: Client, instance_id: String) -> Self {
        Self {
            client,
            instance_id,
        }
    }

    /// Starts the run and returns at once. The start is done when the receipt
    /// of its command id reads back through [`Self::wait_receipt`].
    pub(crate) async fn start_run(&self, input: &RunStartInput) -> Result<()> {
        let payload = serde_json::to_string(input).context("cannot encode the run start")?;
        self.client
            .start_orchestration(&self.instance_id, ORCHESTRATION_NAME, payload)
            .await
            .context("cannot start the ledger run")?;
        Ok(())
    }

    /// Puts one command on the durable queue, behind every command before it.
    pub(crate) async fn enqueue_command(&self, envelope: &CommandEnvelope) -> Result<()> {
        self.client
            .enqueue_event_typed(&self.instance_id, COMMAND_QUEUE, envelope)
            .await
            .context("cannot queue the ledger command")?;
        Ok(())
    }

    /// The receipt of one command, once the orchestration has filed it.
    pub(crate) async fn wait_receipt(
        &self,
        command_id: &str,
        timeout: Duration,
    ) -> Result<Receipt> {
        let receipt = self
            .client
            .wait_for_kv_value_typed::<Receipt>(
                &self.instance_id,
                &receipt_key(command_id),
                timeout,
            )
            .await
            .with_context(|| format!("no receipt for command {command_id}"))?;
        Ok(receipt)
    }

    /// The receipt of one command when it is already filed, without waiting.
    pub(crate) async fn receipt(&self, command_id: &str) -> Result<Option<Receipt>> {
        let receipt = self
            .client
            .get_kv_value_typed::<Receipt>(&self.instance_id, &receipt_key(command_id))
            .await
            .context("cannot read the command receipt")?;
        Ok(receipt)
    }

    /// The raw status of the instance. This reads the store alone and boots
    /// no runtime, which is what `status` is.
    pub(crate) async fn status(&self) -> Result<OrchestrationStatus> {
        let status = self
            .client
            .get_orchestration_status(&self.instance_id)
            .await
            .context("cannot read the run status")?;
        Ok(status)
    }

    /// The mirrored snapshot of the run, from `custom_status` while it runs
    /// and from its output once it has finished.
    pub(crate) async fn snapshot(&self) -> Result<Option<Snapshot>> {
        for _ in 0..SNAPSHOT_READS {
            let text = match self.status().await? {
                OrchestrationStatus::NotFound => return Ok(None),
                OrchestrationStatus::Running { custom_status, .. } => custom_status,
                OrchestrationStatus::Completed {
                    output,
                    custom_status,
                    ..
                } => Some(output)
                    .filter(|output| !output.is_empty())
                    .or(custom_status),
                OrchestrationStatus::Failed { details, .. } => {
                    anyhow::bail!("the ledger run failed: {details:?}")
                }
            };
            let Some(text) = text else {
                return Ok(None);
            };
            if let Some(text) = self.mirrored_snapshot_text(text).await? {
                let snapshot =
                    serde_json::from_str(&text).context("cannot read the mirrored run snapshot")?;
                return Ok(Some(snapshot));
            }
        }
        anyhow::bail!(
            "the paged run snapshot kept changing across {SNAPSHOT_READS} reads. Run the command again"
        )
    }

    /// The snapshot text that `mirrored` stands for: `mirrored` itself, or the pages a
    /// pointer names. `None` when the pages belong to another turn than the pointer, which a
    /// reader sees while a command is being applied, so the caller reads the status again.
    pub(crate) async fn mirrored_snapshot_text(&self, mirrored: String) -> Result<Option<String>> {
        resolve_mirrored_text(&self.client, &self.instance_id, mirrored).await
    }

    /// Cancels the instance, as a restart does with the run it replaces.
    pub(crate) async fn cancel(&self, reason: &str) -> Result<()> {
        self.client
            .cancel_instance(&self.instance_id, reason)
            .await
            .context("cannot cancel the ledger run")?;
        Ok(())
    }
}

/// What the CLI sends to a run: either starting a new run or enqueueing one command.
enum Sent {
    Start(Box<RunStartInput>),
    Command(CommandEnvelope),
}

/// Runs `sent` end to end on an embedded local SQLite runtime, or forwards it to the remote store.
fn dispatch(
    config: &ProviderConfig,
    instance_id: &str,
    activities: ActivityRegistry,
    sent: Sent,
    timeout: Duration,
) -> Result<(Snapshot, Receipt)> {
    let db_path = match config {
        ProviderConfig::Sqlite { db_path } => db_path.clone(),
        #[cfg(feature = "ledger-distributed")]
        ProviderConfig::Postgres { .. } => {
            return send_remote(config, instance_id, sent, timeout);
        }
    };
    let instance_id = instance_id.to_owned();
    let mut lazy = LazyTokio::new();
    let (snapshot, receipt) = lazy.block_on(async move {
        let store = open_sqlite_store(&db_path).await?;
        let runtime = start_local_runtime(Arc::clone(&store), activities).await;
        let client = LedgerOrchestratorClient::new(store, instance_id);
        let (command_id, missing, pushed) = match sent {
            Sent::Command(envelope) => {
                let res = client.enqueue_command(&envelope).await;
                (
                    envelope.command_id,
                    "the run has no mirrored snapshot after its command",
                    res,
                )
            }
            Sent::Start(input) => {
                let res = client.start_run(&input).await;
                (
                    input.command_id,
                    "the run has no mirrored snapshot after its start",
                    res,
                )
            }
        };
        let waited = match pushed {
            Ok(()) => client.wait_receipt(&command_id, timeout).await,
            Err(error) => Err(error),
        };
        runtime.shutdown(Some(1_000)).await;
        let receipt = waited?;
        let snapshot = client.snapshot().await?.context(missing)?;
        Ok::<(Snapshot, Receipt), anyhow::Error>((snapshot, receipt))
    })??;
    Ok((snapshot, receipt))
}

/// One mutating command, end to end, on a runtime built only for it.
///
/// This is the lazy boot in full: the Tokio runtime, the store and the
/// embedded `duroxide` runtime all come up here, the command waits for its
/// own receipt, and both runtimes shut down before the snapshot returns. A
/// receipt that says the command was rejected still returns its snapshot, so
/// the caller can print the stage that comes next and choose its exit code.
pub(super) fn run_command(
    config: &ProviderConfig,
    instance_id: &str,
    activities: ActivityRegistry,
    envelope: &CommandEnvelope,
    timeout: Duration,
) -> Result<(Snapshot, Receipt)> {
    dispatch(
        config,
        instance_id,
        activities,
        Sent::Command(envelope.clone()),
        timeout,
    )
}

/// Starts a run on a runtime built only for it, and waits for its receipt.
pub(super) fn start_command(
    config: &ProviderConfig,
    instance_id: &str,
    activities: ActivityRegistry,
    input: &RunStartInput,
    timeout: Duration,
) -> Result<(Snapshot, Receipt)> {
    dispatch(
        config,
        instance_id,
        activities,
        Sent::Start(Box::new(input.clone())),
        timeout,
    )
}

/// How long the CLI waits for the receipt of a command that workers serve, at the least. A
/// gate waits for a free worker and for its checks, and a worker that dies holds its lease
/// until the lock times out.
#[cfg(feature = "ledger-distributed")]
const REMOTE_WAIT: Duration = Duration::from_secs(3600);

/// Sends a start or a command to a run in the PostgreSQL store, and waits for its receipt.
///
/// No runtime boots here: the workers run every activity. Before the send, the commits the
/// workers need go to the run's branches on the remote, and a fix that was made before the
/// commit the run stands at is rebased onto it first.
#[cfg(feature = "ledger-distributed")]
fn send_remote(
    config: &ProviderConfig,
    instance_id: &str,
    sent: Sent,
    timeout: Duration,
) -> Result<(Snapshot, Receipt)> {
    let ProviderConfig::Postgres { remote, .. } = config else {
        anyhow::bail!("only the PostgreSQL store is served by workers")
    };
    let config = config.clone();
    let remote = remote.clone();
    let instance_id = instance_id.to_owned();
    let mut lazy = LazyTokio::new();
    lazy.block_on(async move {
        let store = open_store(&config).await?;
        let client = LedgerOrchestratorClient::new(store, instance_id.clone());
        let branch = run_branch(&instance_id);
        let command_id = match sent {
            Sent::Start(input) => {
                publish::start(&remote, &branch)?;
                client.start_run(&input).await?;
                input.command_id
            }
            Sent::Command(mut envelope) => {
                if let Command::Gate { fix, head } = &mut envelope.command {
                    let current = (client.snapshot().await?)
                        .context("the run has not published its state yet")?
                        .run
                        .current;
                    *head = publish::fix(&remote, &branch, fix, head, &current)?;
                } else {
                    publish::head(&remote, &branch)?;
                }
                client.enqueue_command(&envelope).await?;
                envelope.command_id
            }
        };
        let receipt = client
            .wait_receipt(&command_id, timeout.max(REMOTE_WAIT))
            .await?;
        let snapshot = client
            .snapshot()
            .await?
            .context("the run has no mirrored snapshot after its command")?;
        Ok::<(Snapshot, Receipt), anyhow::Error>((snapshot, receipt))
    })?
}

/// The commits of a run on the git remote, published from the checkout of the CLI, which
/// `Place::find` made the folder of the process.
#[cfg(feature = "ledger-distributed")]
mod publish {
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    use anyhow::{Context, Result, bail};

    use crate::git;

    fn here() -> &'static Path {
        Path::new(".")
    }

    fn push(remote: &str, refspecs: &[String]) -> Result<()> {
        let mut args = vec!["push", "--quiet", "--force", remote];
        args.extend(refspecs.iter().map(String::as_str));
        git::output(here(), &args)
            .with_context(|| format!("cannot push the commits of the run to {remote}"))?;
        Ok(())
    }

    /// Publishes the commit a run starts from as its `base` and its `head`.
    pub(super) fn start(remote: &str, branch: &str) -> Result<()> {
        push(
            remote,
            &[
                format!("HEAD:refs/heads/{branch}/base"),
                format!("HEAD:refs/heads/{branch}/head"),
            ],
        )
    }

    /// Publishes the commit of the checkout as the `head` of the run.
    pub(super) fn head(remote: &str, branch: &str) -> Result<()> {
        push(remote, &[format!("HEAD:refs/heads/{branch}/head")])
    }

    /// Publishes the fix `fix`, made at `head`, as the branch `fix/<fix>` of the run, and
    /// returns the commit to gate. That is `head` when it stands on `current`, the commit the
    /// run stands at. A fix made before an earlier fix was kept is rebased onto `current` in
    /// a worktree of its own, and the rebased commit is the one the gate measures.
    pub(super) fn fix(
        remote: &str,
        branch: &str,
        fix: &str,
        head: &str,
        current: &str,
    ) -> Result<String> {
        git::output(
            here(),
            &[
                "fetch",
                "--quiet",
                remote,
                &format!("+refs/heads/{branch}/*:refs/remotes/{remote}/{branch}/*"),
            ],
        )
        .with_context(|| format!("cannot fetch the run's branches from {remote}"))?;
        let gated = if is_ancestor(current, head)? {
            head.to_owned()
        } else {
            let rebased = rebase(head, current).with_context(|| {
                format!(
                    "the fix {fix} does not rebase cleanly onto {current}, where the run stands. Rebase it yourself and gate it again"
                )
            })?;
            eprintln!(
                "xpd: the fix {fix} was made before {current}, where the run stands, so it was rebased onto it as {rebased}. Check that commit out with `git reset --hard {rebased}`"
            );
            rebased
        };
        push(
            remote,
            &[
                format!("{gated}:refs/heads/{branch}/fix/{fix}"),
                format!("{gated}:refs/heads/{branch}/head"),
            ],
        )?;
        Ok(gated)
    }

    fn is_ancestor(ancestor: &str, commit: &str) -> Result<bool> {
        let status = Command::new("git")
            .args(["merge-base", "--is-ancestor", ancestor, commit])
            .stdin(Stdio::null())
            .status()
            .context("cannot run git")?;
        match status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => bail!("git cannot compare {ancestor} with {commit}"),
        }
    }

    /// A worktree of the checkout's repository, removed when it is dropped.
    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let path = self.0.to_string_lossy().into_owned();
            let _ = git::output(here(), &["worktree", "remove", "--force", &path]);
        }
    }

    /// `head` rebased onto `onto`, in a detached worktree, so the checkout stays as it is.
    fn rebase(head: &str, onto: &str) -> Result<String> {
        let name = format!("xpd-rebase-{}", std::process::id());
        let path = git::output(here(), &["rev-parse", "--git-path", &name])?;
        let path = PathBuf::from(path.trim());
        let shown = path.to_string_lossy().into_owned();
        git::output(
            here(),
            &["worktree", "add", "--quiet", "--detach", &shown, head],
        )?;
        let scratch = Scratch(path);
        if let Err(error) = git::output(&scratch.0, &["rebase", "--quiet", onto]) {
            let _ = git::output(&scratch.0, &["rebase", "--abort"]);
            return Err(error);
        }
        Ok(git::output(&scratch.0, &["rev-parse", "HEAD"])?
            .trim()
            .to_owned())
    }
}

/// Envelope pairing one workflow decision with its receipt key in Duroxide's KV store.
#[derive(Serialize, Deserialize)]
struct WorkflowDecisionEnvelope<D> {
    receipt: String,
    decision: D,
}

/// Whether opening a local workflow SQLite database creates a new file or requires an existing one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LocalStoreMode {
    Create,
    Existing,
}

/// The folder that holds the SQLite databases of one project's local Duroxide workflow runs.
pub(crate) fn local_run_store_dir(root: &Path, subdir: &str, kind_label: &str) -> Result<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::home_dir().map(|path| path.join(".local/state")))
        .with_context(|| format!("cannot find the user state directory for {kind_label} runs"))?;
    let namespace = Sha256::digest(root.as_os_str().as_encoded_bytes());
    Ok(state.join(subdir).join(format!("{namespace:x}")))
}

/// Resolves the per-project SQLite database path for a local Duroxide workflow run.
pub(crate) fn local_run_store_path(
    root: &Path,
    subdir: &str,
    run: &str,
    mode: LocalStoreMode,
    kind_label: &str,
    unknown_label: &str,
) -> Result<PathBuf> {
    let create = mode == LocalStoreMode::Create;
    let runs = local_run_store_dir(root, subdir, kind_label)?;
    if create {
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.recursive(true).create(&runs)?;
    }
    let path = runs.join(format!("{run}.sqlite"));
    ensure!(
        !path.is_symlink(),
        "invalid {kind_label} database {}",
        path.display()
    );
    ensure!(create || path.is_file(), "unknown {unknown_label} {run}");
    Ok(path)
}

/// Decodes `mirrored` directly or reassembles its KV pages when it is a [`PagedSnapshotPointer`].
pub(crate) async fn resolve_mirrored_text(
    client: &Client,
    instance_id: &str,
    mirrored: String,
) -> Result<Option<String>> {
    let Ok(pointer) = serde_json::from_str::<PagedSnapshotPointer>(&mirrored) else {
        return Ok(Some(mirrored));
    };
    let mut text = String::new();
    for page in 0..pointer.snapshot_pages {
        let part = client
            .get_kv_value(instance_id, &snapshot_page_key(page))
            .await
            .context("cannot read a page of the run snapshot")?;
        let Some(part) = part else {
            return Ok(None);
        };
        text.push_str(&part);
    }
    Ok((snapshot_digest(&text) == pointer.sha256).then_some(text))
}

/// Decodes a workflow's serialized JSON state from a Duroxide orchestration status, resolving
/// paged custom statuses from the instance KV store when needed.
pub(crate) async fn read_mirrored_workflow_state<T: DeserializeOwned>(
    client: &Client,
    run_id: &str,
    initial_status: Option<OrchestrationStatus>,
    workflow_label: &str,
) -> Result<Option<T>> {
    let mut next_status = initial_status;
    for _ in 0..SNAPSHOT_READS {
        let status = match next_status.take() {
            Some(status) => status,
            None => client.get_orchestration_status(run_id).await?,
        };
        let text = match status {
            OrchestrationStatus::Failed { details, .. } => {
                bail!("workflow failed ({workflow_label}): {details:?}")
            }
            OrchestrationStatus::Completed { output, .. }
            | OrchestrationStatus::Running {
                custom_status: Some(output),
                ..
            } => output,
            _ => return Ok(None),
        };
        if let Some(decoded) = resolve_mirrored_text(client, run_id, text).await? {
            return Ok(Some(serde_json::from_str(&decoded)?));
        }
    }
    bail!("the paged {workflow_label} state kept changing across {SNAPSHOT_READS} reads")
}

/// Decodes a workflow's serialized JSON state from a Duroxide orchestration status.
pub(crate) fn read_workflow_state<T: DeserializeOwned>(
    status: OrchestrationStatus,
    workflow_label: &str,
) -> Result<Option<T>> {
    match status {
        OrchestrationStatus::Failed { details, .. } => {
            bail!("workflow failed ({workflow_label}): {details:?}")
        }
        OrchestrationStatus::Completed { output, .. }
        | OrchestrationStatus::Running {
            custom_status: Some(output),
            ..
        } => Ok(Some(serde_json::from_str(&output)?)),
        _ => Ok(None),
    }
}

/// Enqueues a serialized receipt-tagged decision event onto a Duroxide workflow instance.
pub(crate) async fn enqueue_workflow_decision<D: Serialize>(
    client: &Client,
    run_id: &str,
    queue: &str,
    receipt: &str,
    decision: D,
    workflow_label: &str,
) -> Result<()> {
    let payload = serde_json::to_string(&WorkflowDecisionEnvelope {
        receipt: receipt.to_owned(),
        decision,
    })?;
    client
        .enqueue_event(run_id, queue, payload)
        .await
        .with_context(|| format!("cannot send decision to {workflow_label} run"))
}

/// Waits for a workflow receipt acknowledgement or completion and returns the latest state.
pub(crate) async fn wait_for_workflow_receipt<T: DeserializeOwned>(
    client: &Client,
    run_id: &str,
    receipt: &str,
    timeout: Duration,
    workflow_label: &str,
    completed_label: &str,
) -> Result<T> {
    tokio::select! {
        biased;
        reply = client.wait_for_kv_value_typed::<Option<String>>(run_id, receipt, timeout) => {
            if let Some(rejected) = reply? {
                bail!("{rejected}");
            }
            read_mirrored_workflow_state(client, run_id, None, workflow_label)
                .await?
                .with_context(|| format!("missing {workflow_label} state after receipt"))
        }
        done = client.wait_for_orchestration(run_id, timeout) => {
            read_mirrored_workflow_state(client, run_id, Some(done?), workflow_label)
                .await?
                .with_context(|| format!("missing completed {completed_label}"))
        }
    }
}

/// Mirrors `state` via paged `custom_status` so large workflow snapshots never exceed Duroxide's
/// 256 KiB custom-status limit.
pub(crate) fn publish_workflow_state<S: Serialize>(
    ctx: &OrchestrationContext,
    state: &S,
) -> std::result::Result<(), String> {
    let text = serde_json::to_string(state).map_err(|err| err.to_string())?;
    publish_mirrored_text(ctx, text);
    Ok(())
}

/// Publishes a startup failure state and bounded error receipt from a Duroxide orchestration.
pub(crate) fn publish_workflow_error<S: Serialize>(
    ctx: &OrchestrationContext,
    receipt: &str,
    state: &S,
    error: Option<&str>,
) -> std::result::Result<(), String> {
    publish_workflow_state(ctx, state)?;
    let bounded = error.map(|msg| bounded_detail(msg.to_owned()));
    ctx.set_kv_value_typed(receipt, &bounded);
    Ok(())
}

/// Opens or creates a per-project local Duroxide SQLite store and returns `(db_path, provider, client)`.
pub(crate) async fn open_local_workflow_store(
    root: &Path,
    subdir: &str,
    run_id: &str,
    mode: LocalStoreMode,
    kind_label: &str,
    unknown_label: &str,
) -> Result<(PathBuf, Arc<SqliteProvider>, Client)> {
    let db = local_run_store_path(root, subdir, run_id, mode, kind_label, unknown_label)?;
    let sqlite_mode = match mode {
        LocalStoreMode::Create => "rwc",
        LocalStoreMode::Existing => "rw",
    };
    let url = format!("sqlite:{}?mode={sqlite_mode}", db.display());
    let provider = Arc::new(SqliteProvider::new(&url, None).await?);
    let client = Client::new(Arc::<SqliteProvider>::clone(&provider));
    Ok((db, provider, client))
}

/// Initializes stderr tracing for an embedded coordinator worker using `default_level` when
/// `RUST_LOG` is unset.
pub(crate) fn init_workflow_tracing(default_level: &str) {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| default_level.into()),
        )
        .with_writer(std::io::stderr)
        .try_init();
}

/// Settled or waiting state of one item inside [`TrackQueue`].
///
/// There is intentionally no `Active` variant: active selection is held exclusively by
/// [`TrackQueue::active`], making double-active coordinator states unrepresentable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QueueItemStatus {
    Pending,
    Completed,
    Skipped,
}

/// Wire-compatible status serialized into coordinator JSON (`selected` / `objectives`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum QueueWireStatus {
    Pending,
    Active,
    Completed,
    Skipped,
}

/// Final disposition recorded when settling a [`TrackQueue`] item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QueueOutcome {
    Completed,
    Skipped,
}

/// Outcome of settling one item in a [`TrackQueue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QueueStage {
    Active,
    Complete,
}

/// Cursor-based coordinator queue whose type invariants guarantee at most one active item
/// (`active` is always `None` or points to a [`QueueItemStatus::Pending`] item).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrackQueue<T> {
    items: Vec<(T, QueueItemStatus)>,
    active: Option<usize>,
}

impl<T> TrackQueue<T> {
    /// Builds a queue from `(item, wire_status)` entries, normalizing any duplicate active
    /// markers from legacy persisted state to a single cursor on the first active or pending item.
    pub(crate) fn from_wire(entries: Vec<(T, QueueWireStatus)>) -> Self {
        let mut active = None;
        let mut items = Vec::with_capacity(entries.len());
        for (idx, (item, wire)) in entries.into_iter().enumerate() {
            let status = match wire {
                QueueWireStatus::Active => {
                    if active.is_none() {
                        active = Some(idx);
                    }
                    QueueItemStatus::Pending
                }
                QueueWireStatus::Pending => QueueItemStatus::Pending,
                QueueWireStatus::Completed => QueueItemStatus::Completed,
                QueueWireStatus::Skipped => QueueItemStatus::Skipped,
            };
            items.push((item, status));
        }
        if active.is_none() {
            active = items
                .iter()
                .position(|(_, status)| *status == QueueItemStatus::Pending);
        }
        Self { items, active }
    }

    /// Returns the index of the single currently active item, if any.
    pub(crate) fn active_index(&self) -> Option<usize> {
        self.active
    }

    /// Settles `target` (or the active item when `target` is `None`) as completed or skipped.
    ///
    /// When settling a non-active pending item out of order, the existing active cursor is
    /// preserved so two items can never become active simultaneously.
    pub(crate) fn advance<F>(
        &mut self,
        target: Option<usize>,
        outcome: QueueOutcome,
        can_settle: F,
    ) -> Result<(usize, QueueStage)>
    where
        F: FnOnce(&T) -> Result<()>,
    {
        let idx = match target {
            Some(idx) => {
                ensure!(
                    idx < self.items.len(),
                    "queue target index {idx} out of range"
                );
                idx
            }
            None => self.active.context("no active item left to advance")?,
        };
        can_settle(&self.items[idx].0)?;
        self.items[idx].1 = match outcome {
            QueueOutcome::Skipped => QueueItemStatus::Skipped,
            QueueOutcome::Completed => QueueItemStatus::Completed,
        };
        if self.active == Some(idx) || self.active.is_none() {
            self.active = self
                .items
                .iter()
                .position(|(_, status)| *status == QueueItemStatus::Pending);
        }
        let stage = if self.active.is_some() {
            QueueStage::Active
        } else {
            QueueStage::Complete
        };
        Ok((idx, stage))
    }

    /// Consumes the queue back into wire-compatible `(item, QueueWireStatus)` entries.
    pub(crate) fn into_wire(self) -> Vec<(T, QueueWireStatus)> {
        let active = self.active;
        self.items
            .into_iter()
            .enumerate()
            .map(|(idx, (item, status))| {
                let wire = match status {
                    QueueItemStatus::Pending if active == Some(idx) => QueueWireStatus::Active,
                    QueueItemStatus::Pending => QueueWireStatus::Pending,
                    QueueItemStatus::Completed => QueueWireStatus::Completed,
                    QueueItemStatus::Skipped => QueueWireStatus::Skipped,
                };
                (item, wire)
            })
            .collect()
    }
}

/// Runs the shared custom-status / KV-receipt / decision-queue loop for interactive Duroxide workflows.
pub(crate) async fn run_workflow_decision_loop<S, D, F>(
    ctx: &OrchestrationContext,
    queue: &str,
    initial_receipt: String,
    state: &mut S,
    is_complete: impl Fn(&S) -> bool,
    mut apply: F,
) -> std::result::Result<(), String>
where
    S: Serialize,
    D: DeserializeOwned,
    F: AsyncFnMut(&OrchestrationContext, &mut S, D) -> Result<()>,
{
    let mut receipt = initial_receipt;
    let mut rejection = None::<String>;
    loop {
        publish_workflow_state(ctx, state)?;
        ctx.set_kv_value_typed(&receipt, &rejection);
        if is_complete(state) {
            return Ok(());
        }
        let raw = ctx.dequeue_event(queue).await;
        let request: WorkflowDecisionEnvelope<D> =
            serde_json::from_str(&raw).map_err(|err| err.to_string())?;
        ctx.clear_kv_value(receipt);
        receipt = request.receipt;
        rejection = apply(ctx, state, request.decision)
            .await
            .err()
            .map(|err| bounded_detail(err.to_string()));
    }
}
