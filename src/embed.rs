//! The embedding model that `find` ranks by meaning with: where its file lives, the one download
//! of it, and the vector of a text.
//!
//! The model is `EmbeddingGemma` 300M, from <https://ai.google.dev/gemma/docs/embeddinggemma/model_card>.
//! Its vectors are cut to their first `DIMENSIONS` values and normalised again, which the model
//! is trained for.

use std::env;
#[cfg(any(test, all(target_os = "linux", target_env = "gnu")))]
use std::ffi::OsStr;
use std::fs::{self, File};
use std::num::NonZeroU32;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, ensure};
use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::LlamaModel;
use llama_cpp_2::model::params::LlamaModelParams;

use crate::search::DIMENSIONS;
use crate::venv;

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[path = "embed_dynamic.rs"]
mod embed_dynamic;

const FILE: &str = "embeddinggemma-300M-Q8_0.gguf";
/// Pinned to a revision, because `indexes/vectors.bin` holds this file's vectors.
const URL: &str = "https://huggingface.co/ggml-org/embeddinggemma-300M-GGUF/resolve/0f741b5a6585bd53aeb15cd1372c56f2a0f65e12/embeddinggemma-300M-Q8_0.gguf";
const SIZE: u64 = 333_590_944;
/// Longer texts are cut. Most summaries are far shorter.
const TOKENS: u32 = 512;
/// Maximum CPU threads auto-selected from host parallelism when `XPD_EMBED_THREADS` is unset.
/// llama.cpp's barrier spins until every thread arrives, so one descheduled thread stalls the
/// rest: with 12 of 16 cores busy, `find --check` took 382 s on 8 threads and 42 s on 4, at a cost
/// of 11 s against 15 s on idle cores.
const MAX_AUTO_CPU_THREADS: usize = 4;
/// Hard ceiling for `XPD_EMBED_THREADS` overrides.
const MAX_OVERRIDE_CPU_THREADS: usize = 64;
/// Most texts packed into one `encode` call, on CPU and GPU alike.
const EMBED_BATCH_SEQS: usize = 16;
/// Token budget of one `encode` call. Two texts cut to [`TOKENS`] fill it exactly.
const EMBED_UBATCH_TOKENS: u32 = 1024;
const _: () = assert!(
    EMBED_UBATCH_TOKENS >= TOKENS,
    "one cut text must fit one batch"
);
/// Beside the model file. CPU embedders hold it while they encode, so only one of them spins
/// llama.cpp's barrier threads on a host at a time.
const CPU_LOCK_FILE: &str = "embed-cpu.lock";
/// A partial download that has not grown for this long belongs to a run that stopped.
const STALE: Duration = Duration::from_secs(600);
/// Writes the response body of `argv[1]` over `argv[2]`, the empty download file.
const DOWNLOAD_PY: &str = "import hashlib, shutil, sys, urllib.request
with urllib.request.urlopen(sys.argv[1], timeout=60) as response, open(sys.argv[2], 'wb') as out:
    shutil.copyfileobj(response, out, 1 << 20)
with open(sys.argv[2], 'rb') as model:
    if hashlib.file_digest(model, 'sha256').hexdigest() != 'b5ce9d77a3fc4b3b39ccb5643c36777911cc4eb46a66962eadfa3f5f60490d63':
        sys.exit('EmbeddingGemma SHA-256 mismatch')";

#[derive(Debug)]
enum Backend {
    Builtin {
        /// Declared first, because it must be freed before the backend.
        model: LlamaModel,
        backend: LlamaBackend,
        threads: i32,
    },
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    Dynamic(embed_dynamic::DynamicModel),
}

#[derive(Debug)]
struct LoadedModel {
    inner: Backend,
    /// The open [`CPU_LOCK_FILE`] when this model encodes on CPU, and `None` on a GPU.
    cpu_lock: Option<File>,
}

impl LoadedModel {
    fn open() -> Option<Self> {
        let loaded = path().and_then(|path| {
            if !path.is_file() {
                download(&path)?;
            }
            Self::load(&path)
        });
        loaded
            .inspect_err(|e| eprintln!("xpd: {e:#}. Search uses keywords only."))
            .ok()
    }

    fn load(path: &Path) -> Result<Self> {
        let threads = configured_thread_count();
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        if !dynamic_backend_disabled(env::var("XPD_EMBED_BACKEND").ok().as_deref()) {
            let dirs = candidate_backend_dirs(
                env::var_os("XPD_LLAMA_BACKEND_DIR").as_deref(),
                cache_folder().ok().as_deref(),
                data_folder().ok().as_deref(),
            );
            for dir in dirs {
                if let Ok(dynamic) = embed_dynamic::DynamicModel::try_load(&dir, path, threads) {
                    let cpu_lock = if dynamic.has_gpu() {
                        None
                    } else {
                        Some(open_cpu_lock(path)?)
                    };
                    return Ok(Self {
                        inner: Backend::Dynamic(dynamic),
                        cpu_lock,
                    });
                }
            }
        }
        let mut backend = LlamaBackend::init()?;
        backend.void_logs();
        let model = LlamaModel::load_from_file(&backend, path, &LlamaModelParams::default())
            .with_context(|| format!("cannot load the embedding model {}", path.display()))?;
        Ok(Self {
            inner: Backend::Builtin {
                model,
                backend,
                threads,
            },
            cpu_lock: Some(open_cpu_lock(path)?),
        })
    }

    fn embed(&self, texts: &[String], dims: usize) -> Result<Vec<Vec<f32>>> {
        ensure!(
            matches!(dims, 128 | 256 | 512 | 768),
            "unsupported EmbeddingGemma Matryoshka dimension {dims}"
        );
        let cpu_lock = self.cpu_lock.as_ref();
        match &self.inner {
            Backend::Builtin {
                model,
                backend,
                threads,
            } => embed_builtin(model, backend, *threads, cpu_lock, texts, dims),
            #[cfg(all(target_os = "linux", target_env = "gnu"))]
            Backend::Dynamic(dynamic) => dynamic.embed(cpu_lock, texts, dims),
        }
    }
}

/// Opens the [`CPU_LOCK_FILE`] in the folder of the model at `model_path`.
fn open_cpu_lock(model_path: &Path) -> Result<File> {
    let lock_path = model_path.with_file_name(CPU_LOCK_FILE);
    File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("cannot open the embedding lock {}", lock_path.display()))
}

/// The host-wide CPU embedding lock, held for one `encode` call so a short job waits at most
/// one batch of a long one.
struct CpuLock<'a>(&'a File);

impl<'a> CpuLock<'a> {
    /// Blocks until no other process encodes on this host's CPU. Takes nothing on a GPU.
    fn acquire(file: Option<&'a File>) -> Result<Option<Self>> {
        file.map(|file| {
            file.lock().context("cannot take the CPU embedding lock")?;
            Ok(Self(file))
        })
        .transpose()
    }
}

impl Drop for CpuLock<'_> {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

struct EmbedJob {
    texts: Vec<String>,
    dims: usize,
    reply: mpsc::SyncSender<Result<Vec<Vec<f32>>>>,
}

fn spawn_embed_worker() -> Option<Mutex<mpsc::Sender<EmbedJob>>> {
    let (job_tx, job_rx) = mpsc::channel::<EmbedJob>();
    let (ready_tx, ready_rx) = mpsc::sync_channel::<bool>(1);
    let spawned = thread::Builder::new()
        .name("xpd-embed".to_owned())
        .spawn(move || {
            let Some(model) = LoadedModel::open() else {
                let _ = ready_tx.send(false);
                return;
            };
            if ready_tx.send(true).is_err() {
                return;
            }
            while let Ok(job) = job_rx.recv() {
                let result = model.embed(&job.texts, job.dims);
                let _ = job.reply.send(result);
            }
        });
    if spawned.is_err() {
        return None;
    }
    ready_rx
        .recv()
        .ok()
        .filter(|&ready| ready)
        .map(|_| Mutex::new(job_tx))
}

#[derive(Debug, Clone)]
pub(crate) struct Model {
    tx: Arc<Mutex<mpsc::Sender<EmbedJob>>>,
}

impl Model {
    /// Returns a handle to the process-cached embedding model, loading or downloading it once on
    /// a dedicated worker thread. Returns `None` when unavailable after logging one stderr line.
    pub(crate) fn open() -> Option<Self> {
        static SHARED_WORKER: OnceLock<Option<Mutex<mpsc::Sender<EmbedJob>>>> = OnceLock::new();
        let locked = SHARED_WORKER.get_or_init(spawn_embed_worker).as_ref()?;
        let tx = locked.lock().ok()?.clone();
        Some(Self {
            tx: Arc::new(Mutex::new(tx)),
        })
    }

    pub(crate) fn queries(&self, queries: &[&str]) -> Result<Vec<Vec<f32>>> {
        let texts: Vec<_> = queries
            .iter()
            .map(|query| format!("task: search result | query: {query}"))
            .collect();
        self.embed(texts, DIMENSIONS)
    }

    /// The vectors of index records, each given by its name and summary.
    pub(crate) fn documents(&self, records: &[(&str, &str)]) -> Result<Vec<Vec<f32>>> {
        let texts: Vec<String> = records
            .iter()
            .map(|(name, summary)| format!("title: {name} | text: {summary}"))
            .collect();
        self.embed(texts, DIMENSIONS)
    }

    /// Code-retrieval document vectors for source definitions (`title: {name} | text: {source}`).
    pub(crate) fn code_documents(
        &self,
        records: &[(&str, &str)],
        dims: usize,
    ) -> Result<Vec<Vec<f32>>> {
        let texts: Vec<String> = records
            .iter()
            .map(|(name, source)| format!("title: {name} | text: {source}"))
            .collect();
        self.embed(texts, dims)
    }

    /// Code-retrieval query vectors (`task: code retrieval | query: {snippet}`).
    pub(crate) fn code_queries(&self, queries: &[&str], dims: usize) -> Result<Vec<Vec<f32>>> {
        let texts: Vec<String> = queries
            .iter()
            .map(|query| format!("task: code retrieval | query: {query}"))
            .collect();
        self.embed(texts, dims)
    }

    fn embed(&self, texts: Vec<String>, dims: usize) -> Result<Vec<Vec<f32>>> {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.tx
            .lock()
            .map_err(|_| anyhow::anyhow!("embedding sender lock poisoned"))?
            .send(EmbedJob {
                texts,
                dims,
                reply: reply_tx,
            })
            .map_err(|_| anyhow::anyhow!("embedding worker thread stopped unexpectedly"))?;
        reply_rx
            .recv()
            .map_err(|_| anyhow::anyhow!("embedding worker thread dropped reply"))?
    }
}

fn embed_builtin(
    model: &LlamaModel,
    backend: &LlamaBackend,
    threads: i32,
    cpu_lock: Option<&File>,
    texts: &[String],
    dims: usize,
) -> Result<Vec<Vec<f32>>> {
    if texts.is_empty() {
        return Ok(Vec::new());
    }
    let vocab = model.vocab();
    let limit = usize::try_from(TOKENS).context("TOKENS fits usize")?;
    let tokenized: Vec<_> = texts
        .iter()
        .map(|text| {
            let mut tokens = vocab.tokenize(text.as_bytes(), true, false);
            truncate_tokens(&mut tokens, limit);
            tokens
        })
        .collect();
    let budget = usize::try_from(EMBED_UBATCH_TOKENS).context("token budget fits usize")?;
    let lengths: Vec<usize> = tokenized.iter().map(Vec::len).collect();
    let batches = pack_token_batches(&lengths, EMBED_BATCH_SEQS, budget);
    let params = LlamaContextParams::default()
        .with_embeddings(true)
        .with_n_ctx(NonZeroU32::new(EMBED_UBATCH_TOKENS))
        .with_n_batch(EMBED_UBATCH_TOKENS)
        .with_n_ubatch(EMBED_UBATCH_TOKENS)
        .with_n_seq_max(u32::try_from(EMBED_BATCH_SEQS).context("batch size fits u32")?)
        .with_n_threads(threads)
        .with_n_threads_batch(threads);
    let mut context = model.new_context(backend, params)?;
    let seqs = i32::try_from(EMBED_BATCH_SEQS).context("batch size fits i32")?;
    let mut batch = LlamaBatch::new(budget, seqs);
    let mut vectors = Vec::with_capacity(texts.len());
    for range in batches {
        batch.clear();
        for (seq_id, tokens) in (0_i32..).zip(&tokenized[range.clone()]) {
            batch.add_sequence(tokens, seq_id, false)?;
        }
        context.clear_kv_cache();
        {
            let _held = CpuLock::acquire(cpu_lock)?;
            context.encode(&mut batch)?;
        }
        for seq_id in (0_i32..).take(range.len()) {
            let full = context.embeddings_seq_ith(seq_id)?;
            ensure!(
                full.len() >= dims,
                "embedding model returned {} values, fewer than requested {dims}",
                full.len()
            );
            vectors.push(normalised(&full[..dims]));
        }
    }
    Ok(vectors)
}

fn configured_thread_count() -> i32 {
    let available = std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get);
    let override_val = env::var("XPD_EMBED_THREADS").ok();
    resolve_thread_count(available, override_val.as_deref())
}

/// Resolves the embedding CPU thread count from available parallelism and an optional env override.
fn resolve_thread_count(available: usize, override_env: Option<&str>) -> i32 {
    let chosen = override_env
        .and_then(|raw| raw.trim().parse::<usize>().ok())
        .filter(|&count| count > 0)
        .map_or_else(
            || available.clamp(1, MAX_AUTO_CPU_THREADS),
            |count| count.clamp(1, MAX_OVERRIDE_CPU_THREADS),
        );
    i32::try_from(chosen).unwrap_or(4)
}

/// Truncates `tokens` to `limit` while keeping the final separator token intact.
fn truncate_tokens<T: Copy>(tokens: &mut Vec<T>, limit: usize) {
    if limit == 0 {
        tokens.clear();
        return;
    }
    if tokens.len() > limit {
        let last = tokens[tokens.len() - 1];
        tokens.truncate(limit - 1);
        tokens.push(last);
    }
}

/// Packs consecutive token sequence lengths into contiguous ranges bounded by `max_seqs` and `max_tokens`.
fn pack_token_batches(lengths: &[usize], max_seqs: usize, max_tokens: usize) -> Vec<Range<usize>> {
    let seq_cap = max_seqs.max(1);
    let mut batches = Vec::new();
    let mut start = 0;
    while start < lengths.len() {
        let mut end = start;
        let mut used_tokens = 0_usize;
        while end < lengths.len() && (end - start) < seq_cap {
            let next_len = lengths[end];
            if end > start && used_tokens.saturating_add(next_len) > max_tokens {
                break;
            }
            used_tokens = used_tokens.saturating_add(next_len);
            end += 1;
        }
        batches.push(start..end);
        start = end;
    }
    batches
}

/// Returns candidate directories searched for an optional dynamic `libllama.so.1` runtime.
#[cfg(any(test, all(target_os = "linux", target_env = "gnu")))]
fn candidate_backend_dirs(
    env_dir: Option<&OsStr>,
    cache_dir: Option<&Path>,
    data_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut push_unique = |candidate: PathBuf| {
        if !dirs.contains(&candidate) {
            dirs.push(candidate);
        }
    };
    if let Some(raw) = env_dir.filter(|value| !value.is_empty()) {
        push_unique(PathBuf::from(raw));
    }
    if let Some(cache) = cache_dir {
        push_unique(cache.join("backends"));
    }
    if let Some(data) = data_dir {
        push_unique(data.join("backends"));
    }
    dirs
}

/// Returns true when the user explicitly forced the built-in CPU backend via `XPD_EMBED_BACKEND=cpu`.
#[cfg(any(test, all(target_os = "linux", target_env = "gnu")))]
fn dynamic_backend_disabled(env_backend: Option<&str>) -> bool {
    env_backend.is_some_and(|raw| raw.trim().eq_ignore_ascii_case("cpu"))
}

fn normalised(vector: &[f32]) -> Vec<f32> {
    let norm = vector
        .iter()
        .map(|v| v * v)
        .sum::<f32>()
        .sqrt()
        .max(f32::EPSILON);
    vector.iter().map(|v| v / norm).collect()
}

/// Where the model file is kept, in the `models` folder of [`cache_folder`].
fn path() -> Result<PathBuf> {
    Ok(cache_folder()?.join("models").join(FILE))
}

/// The folder for installed companion data files: `$XDG_DATA_HOME/xpd`, or else `xpd` in the
/// platform's user data folder.
pub(crate) fn data_folder() -> Result<PathBuf> {
    let var = |name| env::var_os(name).filter(|value| !value.is_empty());
    let data = if let Some(data) = var("XDG_DATA_HOME") {
        PathBuf::from(data)
    } else if cfg!(windows) {
        PathBuf::from(var("LOCALAPPDATA").context("LOCALAPPDATA is not set")?)
    } else {
        let home = env::home_dir().context("this user has no home folder")?;
        if cfg!(target_os = "macos") {
            home.join("Library").join("Application Support")
        } else {
            home.join(".local").join("share")
        }
    };
    Ok(data.join("xpd"))
}

/// The folder for files that xpd can make again: `$XPD_CACHE_DIR`, `$XDG_CACHE_HOME/xpd`, or the
/// platform's cache folder.
pub(crate) fn cache_folder() -> Result<PathBuf> {
    let var = |name| env::var_os(name).filter(|value| !value.is_empty());
    if let Some(cache) = var("XPD_CACHE_DIR") {
        return Ok(PathBuf::from(cache));
    }
    let cache = if let Some(cache) = var("XDG_CACHE_HOME") {
        PathBuf::from(cache)
    } else if cfg!(windows) {
        PathBuf::from(var("LOCALAPPDATA").context("LOCALAPPDATA is not set")?)
    } else {
        let home = env::home_dir().context("this user has no home folder")?;
        if cfg!(target_os = "macos") {
            home.join("Library").join("Caches")
        } else {
            home.join(".cache")
        }
    };
    Ok(cache.join("xpd"))
}

/// Downloads the model to a file of this process and renames it into place, so a stopped run
/// or a run beside it never leaves a partial model under the real name. The OS releases the
/// lock on exit, including when a downloader is killed.
fn download(path: &Path) -> Result<()> {
    let folder = path.parent().context("the model path has a folder")?;
    fs::create_dir_all(folder)
        .with_context(|| format!("cannot create {} for the embedding model", folder.display()))?;
    let lock = open_cpu_lock(path)?;
    let _held = CpuLock::acquire(Some(&lock))?;
    if path.is_file() {
        return Ok(());
    }
    remove_stale_parts(folder);
    let part = tempfile::Builder::new()
        .prefix(&format!("{FILE}."))
        .suffix(".part")
        .tempfile_in(folder)
        .with_context(|| format!("cannot create a download file in {}", folder.display()))?
        .into_temp_path();
    let python = venv::project_python();
    Command::new(&python)
        .args(["-I", "-c", DOWNLOAD_PY, URL])
        .arg(&part)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| {
            format!(
                "no Python to download the embedding model with ({})",
                python.display()
            )
        })
        .and_then(|child| {
            eprintln!(
                "xpd: downloading the {} MB embedding model once, to {}",
                SIZE / 1_000_000,
                path.display()
            );
            Ok(child.wait_with_output()?)
        })
        .and_then(|output| {
            let reason = String::from_utf8_lossy(&output.stderr);
            ensure!(
                output.status.success(),
                "cannot download the embedding model: {}",
                reason.trim().lines().last().unwrap_or("Python failed")
            );
            let size = fs::metadata(&part)?.len();
            ensure!(
                size == SIZE,
                "the embedding model download has {size} bytes, not {SIZE}"
            );
            Ok(())
        })?;
    part.persist(path)
        .map_err(|error| error.error)
        .with_context(|| format!("cannot move the embedding model to {}", path.display()))
}

/// Removes the partial downloads of runs that stopped before they finished.
fn remove_stale_parts(folder: &Path) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let stopped = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .is_ok_and(|modified| {
                SystemTime::now()
                    .duration_since(modified)
                    .is_ok_and(|age| age > STALE)
            });
        if name.to_string_lossy().starts_with(FILE)
            && name.to_string_lossy().ends_with(".part")
            && stopped
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/embed_scheduling.rs"]
mod embed_scheduling_tests;
