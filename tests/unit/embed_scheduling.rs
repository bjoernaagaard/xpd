use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::{
    EMBED_BATCH_SEQS, EMBED_UBATCH_TOKENS, TOKENS, candidate_backend_dirs,
    dynamic_backend_disabled, pack_token_batches, resolve_thread_count, truncate_tokens,
};

#[test]
fn resolve_thread_count_boundary_table() {
    let cases = [
        ("zero_available_clamps_to_one", 0, None, 1),
        ("single_core", 1, None, 1),
        ("three_cores", 3, None, 3),
        ("four_cores_exact_cap", 4, None, 4),
        ("five_cores_clamps_to_four", 5, None, 4),
        ("sixteen_cores_vps_clamps_to_four", 16, None, 4),
        ("thirty_two_cores_clamps_to_four", 32, None, 4),
        ("valid_override_below_auto", 16, Some("2"), 2),
        ("valid_override_above_auto_cap", 16, Some("12"), 12),
        ("override_clamped_to_hard_cap", 16, Some("128"), 64),
        ("override_with_whitespace", 16, Some(" 8 "), 8),
        ("zero_override_falls_back", 12, Some("0"), 4),
        ("negative_override_falls_back", 12, Some("-4"), 4),
        ("non_numeric_override_falls_back", 12, Some("auto"), 4),
        ("empty_override_falls_back", 12, Some(""), 4),
    ];

    for (name, available, override_env, expected) in cases {
        assert_eq!(
            resolve_thread_count(available, override_env),
            expected,
            "resolve_thread_count case `{name}` failed"
        );
    }
}

struct BatchCase<'a> {
    name: &'a str,
    lengths: &'a [usize],
    max_seqs: usize,
    max_tokens: usize,
    expected: &'a [(usize, usize)],
}

#[test]
fn pack_token_batches_boundary_table() {
    let full = usize::try_from(TOKENS).expect("TOKENS fits usize");
    let budget = usize::try_from(EMBED_UBATCH_TOKENS).expect("EMBED_UBATCH_TOKENS fits usize");
    let full_pair = [full, full, full];
    let one_over_budget = [full, budget - full - 1, 2];
    let seq_cap_plus_one = [40; EMBED_BATCH_SEQS + 1];
    let cases = [
        BatchCase {
            name: "embed_two_full_length_texts_fill_one_batch",
            lengths: &full_pair,
            max_seqs: EMBED_BATCH_SEQS,
            max_tokens: budget,
            expected: &[(0, 2), (2, 3)],
        },
        BatchCase {
            name: "embed_one_token_over_budget_splits",
            lengths: &one_over_budget,
            max_seqs: EMBED_BATCH_SEQS,
            max_tokens: budget,
            expected: &[(0, 2), (2, 3)],
        },
        BatchCase {
            name: "embed_seq_cap_plus_one_splits",
            lengths: &seq_cap_plus_one,
            max_seqs: EMBED_BATCH_SEQS,
            max_tokens: budget,
            expected: &[
                (0, EMBED_BATCH_SEQS),
                (EMBED_BATCH_SEQS, EMBED_BATCH_SEQS + 1),
            ],
        },
        BatchCase {
            name: "empty_input",
            lengths: &[],
            max_seqs: 16,
            max_tokens: 1024,
            expected: &[],
        },
        BatchCase {
            name: "single_sequence",
            lengths: &[40],
            max_seqs: 16,
            max_tokens: 1024,
            expected: &[(0, 1)],
        },
        BatchCase {
            name: "cpu_single_seq_cap",
            lengths: &[40, 40, 40],
            max_seqs: 1,
            max_tokens: 1024,
            expected: &[(0, 1), (1, 2), (2, 3)],
        },
        BatchCase {
            name: "zero_seq_cap_clamps_to_one",
            lengths: &[40, 40],
            max_seqs: 0,
            max_tokens: 1024,
            expected: &[(0, 1), (1, 2)],
        },
        BatchCase {
            name: "exact_token_budget_fit",
            lengths: &[500, 524],
            max_seqs: 16,
            max_tokens: 1024,
            expected: &[(0, 2)],
        },
        BatchCase {
            name: "token_budget_overflow_splits",
            lengths: &[500, 525, 100],
            max_seqs: 16,
            max_tokens: 1024,
            expected: &[(0, 1), (1, 3)],
        },
        BatchCase {
            name: "seq_cap_splits_before_tokens",
            lengths: &[20, 20, 20, 20],
            max_seqs: 2,
            max_tokens: 1024,
            expected: &[(0, 2), (2, 4)],
        },
        BatchCase {
            name: "oversize_single_seq_still_progresses",
            lengths: &[600, 100],
            max_seqs: 16,
            max_tokens: 512,
            expected: &[(0, 1), (1, 2)],
        },
    ];

    for case in cases {
        let got: Vec<(usize, usize)> =
            pack_token_batches(case.lengths, case.max_seqs, case.max_tokens)
                .into_iter()
                .map(|r| (r.start, r.end))
                .collect();
        assert_eq!(
            got, case.expected,
            "pack_token_batches case `{}` failed",
            case.name
        );
    }
}

#[test]
fn pack_token_batches_partition_property() {
    let length_profiles: &[&[usize]] = &[
        &[40; 100],
        &[16, 80, 38, 57, 65, 20, 72, 512, 19, 44, 512, 33],
        &[512, 512, 512, 1, 1, 511],
    ];

    for &lengths in length_profiles {
        for max_seqs in [1, 4, 16] {
            for max_tokens in [512, 1024] {
                let batches = pack_token_batches(lengths, max_seqs, max_tokens);
                let mut cursor = 0;
                for batch in &batches {
                    assert_eq!(
                        batch.start, cursor,
                        "batches must be contiguous starting at {cursor}"
                    );
                    let count = batch.end.saturating_sub(batch.start);
                    assert!(
                        (1..=max_seqs).contains(&count),
                        "batch sequence count {count} must lie in 1..={max_seqs}"
                    );
                    let total_tokens: usize = lengths[batch.clone()].iter().sum();
                    if count > 1 {
                        assert!(
                            total_tokens <= max_tokens,
                            "multi-sequence batch token sum {total_tokens} exceeded {max_tokens}"
                        );
                    }
                    cursor = batch.end;
                }
                assert_eq!(
                    cursor,
                    lengths.len(),
                    "batches must cover all {} sequences",
                    lengths.len()
                );
            }
        }
    }
}

#[test]
fn truncate_tokens_boundary_table() {
    let cases: &[(&str, &[i32], usize, &[i32])] = &[
        ("empty_stays_empty", &[], 4, &[]),
        ("shorter_unchanged", &[2, 10, 1], 4, &[2, 10, 1]),
        ("exact_limit_unchanged", &[2, 10, 20, 1], 4, &[2, 10, 20, 1]),
        (
            "over_limit_preserves_eos",
            &[2, 10, 20, 30, 1],
            4,
            &[2, 10, 20, 1],
        ),
        ("limit_one_keeps_eos", &[2, 10, 1], 1, &[1]),
        ("limit_zero_clears", &[2, 10, 1], 0, &[]),
    ];

    for &(name, input, limit, expected) in cases {
        let mut buf = input.to_vec();
        truncate_tokens(&mut buf, limit);
        assert_eq!(buf, expected, "truncate_tokens case `{name}` failed");
    }
}

#[test]
fn backend_discovery_and_disable_boundary_table() {
    let dirs = candidate_backend_dirs(
        Some(OsStr::new("/opt/llama")),
        Some(Path::new("/cache/xpd")),
        Some(Path::new("/data/xpd")),
    );
    assert_eq!(
        dirs,
        vec![
            PathBuf::from("/opt/llama"),
            PathBuf::from("/cache/xpd/backends"),
            PathBuf::from("/data/xpd/backends"),
        ],
        "env dir must take priority before cache and data backends dirs"
    );

    let dedup = candidate_backend_dirs(
        Some(OsStr::new("/cache/xpd/backends")),
        Some(Path::new("/cache/xpd")),
        None,
    );
    assert_eq!(
        dedup,
        vec![PathBuf::from("/cache/xpd/backends")],
        "duplicate candidate directories must be deduplicated"
    );

    let empty_env = candidate_backend_dirs(Some(OsStr::new("")), Some(Path::new("/c")), None);
    assert_eq!(
        empty_env,
        vec![PathBuf::from("/c/backends")],
        "empty env override must be ignored"
    );

    assert!(
        dynamic_backend_disabled(Some("cpu")),
        "lowercase cpu must disable dynamic backend"
    );
    assert!(
        dynamic_backend_disabled(Some(" CPU ")),
        "trimmed uppercase CPU must disable dynamic backend"
    );
    assert!(
        !dynamic_backend_disabled(Some("auto")),
        "auto must allow dynamic backend"
    );
    assert!(
        !dynamic_backend_disabled(None),
        "unset env must allow dynamic backend"
    );
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
fn dynamic_llama_abi_layout_matches_v1() {
    use std::mem::{align_of, offset_of, size_of};

    use super::embed_dynamic::{LlamaBatch, LlamaContextParams, LlamaModelParams};

    assert_eq!(
        size_of::<LlamaModelParams>(),
        80,
        "LlamaModelParams size must match libllama.so.1"
    );
    assert_eq!(
        align_of::<LlamaModelParams>(),
        8,
        "LlamaModelParams alignment must match libllama.so.1"
    );
    assert_eq!(
        offset_of!(LlamaModelParams, n_gpu_layers),
        16,
        "n_gpu_layers offset must match libllama.so.1"
    );
    assert_eq!(
        offset_of!(LlamaModelParams, vocab_only),
        72,
        "vocab_only offset must match libllama.so.1"
    );
    assert_eq!(
        offset_of!(LlamaModelParams, load_mtp),
        77,
        "load_mtp offset must match libllama.so.1"
    );

    assert_eq!(
        size_of::<LlamaContextParams>(),
        176,
        "LlamaContextParams size must match libllama.so.1"
    );
    assert_eq!(
        align_of::<LlamaContextParams>(),
        8,
        "LlamaContextParams alignment must match libllama.so.1"
    );
    assert_eq!(
        offset_of!(LlamaContextParams, n_threads),
        28,
        "n_threads offset must match libllama.so.1"
    );
    assert_eq!(
        offset_of!(LlamaContextParams, n_threads_batch),
        32,
        "n_threads_batch offset must match libllama.so.1"
    );
    assert_eq!(
        offset_of!(LlamaContextParams, embeddings),
        144,
        "embeddings offset must match libllama.so.1"
    );
    assert_eq!(
        offset_of!(LlamaContextParams, ctx_other),
        168,
        "ctx_other offset must match libllama.so.1"
    );

    assert_eq!(
        size_of::<LlamaBatch>(),
        56,
        "LlamaBatch size must match libllama.so.1"
    );
    assert_eq!(
        align_of::<LlamaBatch>(),
        8,
        "LlamaBatch alignment must match libllama.so.1"
    );
}
