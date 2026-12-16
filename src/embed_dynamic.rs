//! Runtime dynamic `libllama.so.1` backend loader for Linux glibc hosts.
//!
//! When an external `llama.cpp` runtime directory containing `libllama.so.1` and `libggml.so.1`
//! (such as an official CUDA or dynamic-CPU release) is present, xpd loads it via `dlopen` without
//! adding build-time CUDA dependencies to portable wheels. Any missing directory, ABI mismatch, or
//! load failure falls back cleanly to the built-in static CPU backend.

#![allow(
    unsafe_code,
    reason = "load and call the llama.cpp C API through dynamic library symbols"
)]

use std::ffi::{CString, c_char, c_int, c_void};
use std::fmt;
use std::fs::File;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr;
use std::slice;

use anyhow::{Context, Result, bail, ensure};
use libloading::Library;
use libloading::os::unix::Library as UnixLibrary;

use crate::embed::{
    CpuLock, EMBED_BATCH_SEQS, EMBED_UBATCH_TOKENS, TOKENS, normalised, pack_token_batches,
    truncate_tokens,
};

/// `RTLD_NOW | RTLD_LOCAL` so dynamically loaded `libllama.so.1` stays isolated from static symbols.
const RTLD_NOW_LOCAL: c_int = 0x0002;
const GGML_DEVICE_TYPE_GPU: i32 = 1;
const GGML_DEVICE_TYPE_IGPU: i32 = 2;
const GPU_OFFLOAD_LAYERS: i32 = 99;

/// C ABI layout of `llama_model_params` in `libllama.so.1`.
#[repr(C)]
pub(super) struct LlamaModelParams {
    pub(super) devices: *mut c_void,
    pub(super) tensor_buft_overrides: *const c_void,
    pub(super) n_gpu_layers: i32,
    pub(super) split_mode: i32,
    pub(super) load_mode: i32,
    pub(super) lazy_mode: i32,
    pub(super) main_gpu: i32,
    pub(super) tensor_split: *const f32,
    pub(super) progress_callback: *const c_void,
    pub(super) progress_callback_user_data: *mut c_void,
    pub(super) kv_overrides: *const c_void,
    pub(super) vocab_only: u8,
    pub(super) check_tensors: u8,
    pub(super) use_extra_bufts: u8,
    pub(super) no_host: u8,
    pub(super) no_alloc: u8,
    pub(super) load_mtp: u8,
}

/// C ABI layout of `llama_context_params` in `libllama.so.1`.
#[repr(C)]
pub(super) struct LlamaContextParams {
    pub(super) n_ctx: u32,
    pub(super) n_batch: u32,
    pub(super) n_ubatch: u32,
    pub(super) n_seq_max: u32,
    pub(super) n_rs_seq: u32,
    pub(super) n_outputs_max: u32,
    pub(super) n_outputs_max_per_seq: u32,
    pub(super) n_threads: i32,
    pub(super) n_threads_batch: i32,
    pub(super) ctx_type: i32,
    pub(super) rope_scaling_type: i32,
    pub(super) pooling_type: i32,
    pub(super) attention_type: i32,
    pub(super) flash_attn_type: i32,
    pub(super) rope_freq_base: f32,
    pub(super) rope_freq_scale: f32,
    pub(super) yarn_ext_factor: f32,
    pub(super) yarn_attn_factor: f32,
    pub(super) yarn_beta_fast: f32,
    pub(super) yarn_beta_slow: f32,
    pub(super) yarn_orig_ctx: u32,
    pub(super) cb_eval: *const c_void,
    pub(super) cb_eval_user_data: *mut c_void,
    pub(super) type_k: i32,
    pub(super) type_v: i32,
    pub(super) moe_cache_size: usize,
    pub(super) moe_cache_cpu_share: f32,
    pub(super) abort_callback: *const c_void,
    pub(super) abort_callback_data: *mut c_void,
    pub(super) embeddings: u8,
    pub(super) offload_kqv: u8,
    pub(super) no_perf: u8,
    pub(super) op_offload: u8,
    pub(super) swa_full: u8,
    pub(super) kv_unified: u8,
    pub(super) samplers: *mut c_void,
    pub(super) n_samplers: usize,
    pub(super) ctx_other: *mut c_void,
}

/// C ABI layout of `llama_batch` in `libllama.so.1`.
#[repr(C)]
pub(super) struct LlamaBatch {
    pub(super) n_tokens: i32,
    pub(super) token: *mut i32,
    pub(super) embd: *mut f32,
    pub(super) pos: *mut i32,
    pub(super) n_seq_id: *mut i32,
    pub(super) seq_id: *mut *mut i32,
    pub(super) logits: *mut i8,
}

type LogCallback = unsafe extern "C" fn(c_int, *const c_char, *mut c_void);

type GgmlLoadAllFromPathFn = unsafe extern "C" fn(*const c_char);
type GgmlDevByTypeFn = unsafe extern "C" fn(i32) -> *mut c_void;
type LlamaLogSetFn = unsafe extern "C" fn(Option<LogCallback>, *mut c_void);
type LlamaBackendInitFn = unsafe extern "C" fn();
type LlamaBackendFreeFn = unsafe extern "C" fn();
type LlamaModelDefaultParamsFn = unsafe extern "C" fn() -> LlamaModelParams;
type LlamaModelLoadFromFileFn =
    unsafe extern "C" fn(*const c_char, LlamaModelParams) -> *mut c_void;
type LlamaModelFreeFn = unsafe extern "C" fn(*mut c_void);
type LlamaModelGetVocabFn = unsafe extern "C" fn(*const c_void) -> *const c_void;
type LlamaTokenizeFn =
    unsafe extern "C" fn(*const c_void, *const c_char, i32, *mut i32, i32, bool, bool) -> i32;
type LlamaContextDefaultParamsFn = unsafe extern "C" fn() -> LlamaContextParams;
type LlamaInitFromModelFn = unsafe extern "C" fn(*mut c_void, LlamaContextParams) -> *mut c_void;
type LlamaFreeFn = unsafe extern "C" fn(*mut c_void);
type LlamaGetMemoryFn = unsafe extern "C" fn(*const c_void) -> *mut c_void;
type LlamaMemoryClearFn = unsafe extern "C" fn(*mut c_void, bool);
type LlamaEncodeFn = unsafe extern "C" fn(*mut c_void, LlamaBatch) -> i32;
type LlamaGetEmbeddingsSeqFn = unsafe extern "C" fn(*mut c_void, i32) -> *const f32;

unsafe extern "C" fn silence_log(_level: c_int, _text: *const c_char, _user_data: *mut c_void) {}

struct DynamicApi {
    load_all_from_path: GgmlLoadAllFromPathFn,
    dev_by_type: GgmlDevByTypeFn,
    log_set: LlamaLogSetFn,
    backend_init: LlamaBackendInitFn,
    backend_free: LlamaBackendFreeFn,
    model_default_params: LlamaModelDefaultParamsFn,
    model_load_from_file: LlamaModelLoadFromFileFn,
    model_free: LlamaModelFreeFn,
    model_get_vocab: LlamaModelGetVocabFn,
    tokenize: LlamaTokenizeFn,
    context_default_params: LlamaContextDefaultParamsFn,
    init_from_model: LlamaInitFromModelFn,
    context_free: LlamaFreeFn,
    get_memory: LlamaGetMemoryFn,
    memory_clear: LlamaMemoryClearFn,
    encode: LlamaEncodeFn,
    get_embeddings_seq: LlamaGetEmbeddingsSeqFn,
}

/// Loaded `EmbeddingGemma` model backed by an external `libllama.so.1` runtime.
pub(super) struct DynamicModel {
    model: *mut c_void,
    vocab: *const c_void,
    api: DynamicApi,
    has_gpu: bool,
    threads: i32,
    _lib_llama: Library,
    _lib_ggml: Library,
}

impl fmt::Debug for DynamicModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DynamicModel")
            .field("has_gpu", &self.has_gpu)
            .field("threads", &self.threads)
            .finish_non_exhaustive()
    }
}

impl Drop for DynamicModel {
    fn drop(&mut self) {
        if !self.model.is_null() {
            // SAFETY: `self.model` was returned by `llama_model_load_from_file` and is freed once before backend teardown.
            unsafe { (self.api.model_free)(self.model) };
            self.model = ptr::null_mut();
        }
        // SAFETY: `llama_backend_init` succeeded during construction and `_lib_llama` remains loaded until after `Drop::drop`.
        unsafe { (self.api.backend_free)() };
    }
}

struct ContextGuard<'a> {
    ctx: *mut c_void,
    free_fn: LlamaFreeFn,
    _marker: std::marker::PhantomData<&'a DynamicModel>,
}

impl Drop for ContextGuard<'_> {
    fn drop(&mut self) {
        if !self.ctx.is_null() {
            // SAFETY: `self.ctx` was created by `llama_init_from_model` and is valid for `'a`.
            unsafe { (self.free_fn)(self.ctx) };
            self.ctx = ptr::null_mut();
        }
    }
}

fn load_symbol<T: Copy>(lib: &Library, name: &[u8]) -> Result<T> {
    // SAFETY: Caller specifies the exact C ABI function pointer type matching `libllama.so.1` / `libggml.so.1`.
    let symbol = unsafe { lib.get::<T>(name) }
        .with_context(|| format!("missing symbol {}", String::from_utf8_lossy(name)))?;
    Ok(*symbol)
}

fn open_local_library(path: &Path) -> Result<Library> {
    // SAFETY: Loading a shared library from a verified path with `RTLD_NOW | RTLD_LOCAL`.
    let unix_lib = unsafe { UnixLibrary::open(Some(path), RTLD_NOW_LOCAL) }
        .with_context(|| format!("cannot open {}", path.display()))?;
    Ok(Library::from(unix_lib))
}

fn path_to_cstring(path: &Path) -> Result<CString> {
    CString::new(path.as_os_str().as_bytes())
        .with_context(|| format!("path contains interior NUL: {}", path.display()))
}

impl DynamicModel {
    /// Attempts to open `model_path` using `libllama.so.1` and `libggml.so.1` in `backend_dir`.
    pub(super) fn try_load(backend_dir: &Path, model_path: &Path, threads: i32) -> Result<Self> {
        let ggml_path = backend_dir.join("libggml.so.1");
        let llama_path = backend_dir.join("libllama.so.1");
        ensure!(
            ggml_path.is_file() && llama_path.is_file(),
            "dynamic runtime not present in {}",
            backend_dir.display()
        );

        let lib_ggml = open_local_library(&ggml_path)?;
        let lib_llama = open_local_library(&llama_path)?;

        let api = DynamicApi {
            load_all_from_path: load_symbol(&lib_ggml, b"ggml_backend_load_all_from_path\0")?,
            dev_by_type: load_symbol(&lib_ggml, b"ggml_backend_dev_by_type\0")?,
            log_set: load_symbol(&lib_llama, b"llama_log_set\0")?,
            backend_init: load_symbol(&lib_llama, b"llama_backend_init\0")?,
            backend_free: load_symbol(&lib_llama, b"llama_backend_free\0")?,
            model_default_params: load_symbol(&lib_llama, b"llama_model_default_params\0")?,
            model_load_from_file: load_symbol(&lib_llama, b"llama_model_load_from_file\0")?,
            model_free: load_symbol(&lib_llama, b"llama_model_free\0")?,
            model_get_vocab: load_symbol(&lib_llama, b"llama_model_get_vocab\0")?,
            tokenize: load_symbol(&lib_llama, b"llama_tokenize\0")?,
            context_default_params: load_symbol(&lib_llama, b"llama_context_default_params\0")?,
            init_from_model: load_symbol(&lib_llama, b"llama_init_from_model\0")?,
            context_free: load_symbol(&lib_llama, b"llama_free\0")?,
            get_memory: load_symbol(&lib_llama, b"llama_get_memory\0")?,
            memory_clear: load_symbol(&lib_llama, b"llama_memory_clear\0")?,
            encode: load_symbol(&lib_llama, b"llama_encode\0")?,
            get_embeddings_seq: load_symbol(&lib_llama, b"llama_get_embeddings_seq\0")?,
        };

        // SAFETY: `silence_log` matches `ggml_log_callback` and lives for `'static`.
        unsafe { (api.log_set)(Some(silence_log), ptr::null_mut()) };

        let dir_c = path_to_cstring(backend_dir)?;
        // SAFETY: `dir_c` is a valid NUL-terminated path string for `ggml_backend_load_all_from_path`.
        unsafe { (api.load_all_from_path)(dir_c.as_ptr()) };

        // SAFETY: Backends have been registered via `ggml_backend_load_all_from_path`.
        unsafe { (api.backend_init)() };

        // SAFETY: `ggml_backend_dev_by_type` queries the loaded backend registry for a discrete GPU.
        let discrete_gpu = unsafe { (api.dev_by_type)(GGML_DEVICE_TYPE_GPU) };
        // SAFETY: `ggml_backend_dev_by_type` queries the loaded backend registry for an integrated GPU.
        let integrated_gpu = unsafe { (api.dev_by_type)(GGML_DEVICE_TYPE_IGPU) };
        let has_gpu = !discrete_gpu.is_null() || !integrated_gpu.is_null();

        // SAFETY: `llama_model_default_params` returns a value-initialized `LlamaModelParams`.
        let mut mparams = unsafe { (api.model_default_params)() };
        mparams.n_gpu_layers = if has_gpu { GPU_OFFLOAD_LAYERS } else { 0 };

        let model_c = path_to_cstring(model_path)?;
        // SAFETY: `model_c` is a valid NUL-terminated path string and `mparams` came from `llama_model_default_params`.
        let model = unsafe { (api.model_load_from_file)(model_c.as_ptr(), mparams) };
        if model.is_null() {
            // SAFETY: Balances `llama_backend_init` before returning an error.
            unsafe { (api.backend_free)() };
            bail!(
                "dynamic libllama failed to load model {}",
                model_path.display()
            );
        }

        // SAFETY: `model` is a valid non-null `llama_model*` owned by `Self`.
        let vocab = unsafe { (api.model_get_vocab)(model) };
        if vocab.is_null() {
            // SAFETY: Frees `model` before returning an error.
            unsafe { (api.model_free)(model) };
            // SAFETY: Balances `llama_backend_init` before returning an error.
            unsafe { (api.backend_free)() };
            bail!("dynamic libllama returned null vocab");
        }

        Ok(Self {
            model,
            vocab,
            api,
            has_gpu,
            threads,
            _lib_llama: lib_llama,
            _lib_ggml: lib_ggml,
        })
    }

    /// Whether the loaded runtime offloads to a discrete or integrated GPU.
    pub(super) const fn has_gpu(&self) -> bool {
        self.has_gpu
    }

    fn tokenize_text(&self, text: &str, limit: usize) -> Result<Vec<i32>> {
        let text_len = i32::try_from(text.len()).context("input text exceeds i32::MAX bytes")?;
        let mut cap = text.len().saturating_add(16).max(32);
        let cap_i32 = i32::try_from(cap).unwrap_or(i32::MAX);
        let mut tokens = vec![0_i32; cap];
        // SAFETY: `self.vocab` is valid, `text` points to `text_len` bytes, and `tokens` holds `cap_i32` slots.
        let mut count = unsafe {
            (self.api.tokenize)(
                self.vocab,
                text.as_ptr().cast(),
                text_len,
                tokens.as_mut_ptr(),
                cap_i32,
                true,
                false,
            )
        };
        if count < 0 {
            let needed = usize::try_from(count.saturating_neg())
                .context("negative token count could not convert to usize")?;
            cap = needed;
            let needed_i32 = i32::try_from(cap).context("token count exceeds i32::MAX")?;
            tokens.resize(cap, 0);
            // SAFETY: `tokens` has been resized to `needed_i32` slots for the retry call.
            count = unsafe {
                (self.api.tokenize)(
                    self.vocab,
                    text.as_ptr().cast(),
                    text_len,
                    tokens.as_mut_ptr(),
                    needed_i32,
                    true,
                    false,
                )
            };
        }
        ensure!(
            count >= 0,
            "dynamic llama_tokenize failed with code {count}"
        );
        let len = usize::try_from(count).context("token count fits usize")?;
        tokens.truncate(len);
        truncate_tokens(&mut tokens, limit);
        Ok(tokens)
    }

    /// Encodes `texts`, using multi-sequence batching on GPU and single-sequence encoding on CPU.
    /// Holds `cpu_lock`, given only without a GPU, around each `llama_encode`.
    pub(super) fn embed(
        &self,
        cpu_lock: Option<&File>,
        texts: &[String],
        dims: usize,
    ) -> Result<Vec<Vec<f32>>> {
        ensure!(
            dims <= 768,
            "requested embedding dimension {dims} exceeds EmbeddingGemma output size 768"
        );
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let limit = usize::try_from(TOKENS).context("TOKENS fits usize")?;
        let tokenized: Vec<Vec<i32>> = texts
            .iter()
            .map(|text| self.tokenize_text(text, limit))
            .collect::<Result<_>>()?;

        let (max_seqs, n_ctx) = if self.has_gpu {
            (EMBED_BATCH_SEQS, EMBED_UBATCH_TOKENS)
        } else {
            (1, TOKENS)
        };
        let n_ctx_usize = usize::try_from(n_ctx).context("n_ctx fits usize")?;
        let n_seq_max = u32::try_from(max_seqs).context("max_seqs fits u32")?;

        // SAFETY: `llama_context_default_params` returns a value-initialized `LlamaContextParams`.
        let mut cparams = unsafe { (self.api.context_default_params)() };
        cparams.embeddings = 1;
        cparams.n_ctx = n_ctx;
        cparams.n_batch = n_ctx;
        cparams.n_ubatch = n_ctx;
        cparams.n_seq_max = n_seq_max;
        cparams.n_threads = self.threads;
        cparams.n_threads_batch = self.threads;

        // SAFETY: `self.model` is valid for `&self` and `cparams` came from `llama_context_default_params`.
        let ctx_ptr = unsafe { (self.api.init_from_model)(self.model, cparams) };
        ensure!(
            !ctx_ptr.is_null(),
            "dynamic llama_init_from_model returned null"
        );
        let ctx = ContextGuard {
            ctx: ctx_ptr,
            free_fn: self.api.context_free,
            _marker: std::marker::PhantomData,
        };

        let lengths: Vec<usize> = tokenized.iter().map(Vec::len).collect();
        let batches = pack_token_batches(&lengths, max_seqs, n_ctx_usize);

        let mut token_buf = Vec::with_capacity(n_ctx_usize);
        let mut pos_buf = Vec::with_capacity(n_ctx_usize);
        let mut n_seq_id_buf = Vec::with_capacity(n_ctx_usize);
        let mut seq_id_storage = Vec::with_capacity(n_ctx_usize);
        let mut seq_id_ptrs = Vec::with_capacity(n_ctx_usize);
        let mut logits_buf = Vec::with_capacity(n_ctx_usize);
        let mut vectors = Vec::with_capacity(texts.len());

        for range in batches {
            token_buf.clear();
            pos_buf.clear();
            n_seq_id_buf.clear();
            seq_id_storage.clear();
            logits_buf.clear();

            let seq_count = range.end - range.start;
            for (local_seq, seq) in tokenized[range].iter().enumerate() {
                let seq_id = i32::try_from(local_seq).context("batch sequence id fits i32")?;
                let last_idx = seq.len().saturating_sub(1);
                for (pos_idx, &tok) in seq.iter().enumerate() {
                    let pos = i32::try_from(pos_idx).context("token position fits i32")?;
                    token_buf.push(tok);
                    pos_buf.push(pos);
                    n_seq_id_buf.push(1_i32);
                    seq_id_storage.push(seq_id);
                    logits_buf.push(i8::from(pos_idx == last_idx));
                }
            }

            seq_id_ptrs.clear();
            for slot in &mut seq_id_storage {
                seq_id_ptrs.push(ptr::from_mut(slot));
            }

            let batch = LlamaBatch {
                n_tokens: i32::try_from(token_buf.len()).context("batch tokens fit i32")?,
                token: token_buf.as_mut_ptr(),
                embd: ptr::null_mut(),
                pos: pos_buf.as_mut_ptr(),
                n_seq_id: n_seq_id_buf.as_mut_ptr(),
                seq_id: seq_id_ptrs.as_mut_ptr(),
                logits: logits_buf.as_mut_ptr(),
            };

            // SAFETY: `ctx.ctx` is a live `llama_context*` owned by `ContextGuard`.
            let memory = unsafe { (self.api.get_memory)(ctx.ctx) };
            if !memory.is_null() {
                // SAFETY: `memory` was returned by `llama_get_memory(ctx.ctx)` for the live context.
                unsafe { (self.api.memory_clear)(memory, true) };
            }

            let held = CpuLock::acquire(cpu_lock)?;
            // SAFETY: All `LlamaBatch` buffers stay live and non-aliased for the duration of `llama_encode`.
            let rc = unsafe { (self.api.encode)(ctx.ctx, batch) };
            drop(held);
            ensure!(rc == 0, "dynamic llama_encode failed with status {rc}");

            for local_seq in 0..seq_count {
                let seq_id = i32::try_from(local_seq).context("sequence id fits i32")?;
                // SAFETY: `llama_encode` succeeded for `seq_id`, returning at least `DIMENSIONS` floats or null.
                let emb_ptr = unsafe { (self.api.get_embeddings_seq)(ctx.ctx, seq_id) };
                ensure!(
                    !emb_ptr.is_null(),
                    "dynamic llama_get_embeddings_seq returned null for sequence {seq_id}"
                );
                // SAFETY: `EmbeddingGemma` outputs 768 >= `dims` contiguous `f32` values valid until next encode/free.
                let emb = unsafe { slice::from_raw_parts(emb_ptr, dims) };
                vectors.push(normalised(emb));
            }
        }

        Ok(vectors)
    }
}
