//! Pure multiset workload comparison, scoped sklearn constructor reconciliation, Git tree
//! test-source blob inspection, and canonical acknowledgement digests for `xpd optimize finish`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::pytest_capture::{CaseOutcome, InputDigests, PytestCaptureSnapshot, PytestCaseSnapshot};

/// Explicit disclaimer emitted whenever comparison passes or requests review.
pub(crate) const ASSERTION_EQUIVALENCE_DISCLAIMER: &str = "Matching test IDs and outcomes do not prove semantic assertion equivalence, tolerances, or numerical targets; review changed test and configuration source blobs directly.";

/// Overall finish decision produced by comparing baseline and candidate pytest captures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WorkloadVerdict {
    UnchangedWorkload,
    ReviewRequired,
    ReviewedWorkloadChange,
    HardBlocked,
}

/// Multiplicity delta for missing or added test case identities.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct CaseDelta {
    pub(crate) classname: String,
    pub(crate) name: String,
    pub(crate) count: usize,
    pub(crate) outcome: CaseOutcome,
}

/// Recorded outcome transition or blocking failure/error on one test case instance.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct OutcomeIssue {
    pub(crate) classname: String,
    pub(crate) name: String,
    pub(crate) before: Option<CaseOutcome>,
    pub(crate) after: CaseOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) skip_reason: Option<String>,
}

/// One uniquely reconciled `test_estimator_passes_sklearn_checks` constructor change.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct SklearnReconciledPair {
    pub(crate) classname: String,
    pub(crate) estimator_class: String,
    pub(crate) check_suffix: String,
    pub(crate) old_id: String,
    pub(crate) new_id: String,
    pub(crate) old_constructor: String,
    pub(crate) new_constructor: String,
}

/// One distinct `(estimator_class, old_constructor, new_constructor)` triple.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct ConstructorTriple {
    pub(crate) estimator_class: String,
    pub(crate) old_constructor: String,
    pub(crate) new_constructor: String,
}

/// Ambiguous many-to-one or one-to-many sklearn constructor match that must hard-block.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct AmbiguousSklearnMatch {
    pub(crate) classname: String,
    pub(crate) estimator_class: String,
    pub(crate) check_suffix: String,
    pub(crate) old_ids: Vec<String>,
    pub(crate) new_ids: Vec<String>,
}

/// One changed test or pytest/Hypothesis configuration blob between baseline and candidate.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct ChangedSourceBlob {
    pub(crate) path: String,
    pub(crate) status: String,
    pub(crate) old_blob: String,
    pub(crate) new_blob: String,
}

/// Explicit user acknowledgement binding a finish decision to a canonical comparison digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct WorkloadAcknowledgement {
    pub(crate) digest: String,
    pub(crate) reason: String,
}

/// Full deterministic comparison result between baseline and candidate pytest captures.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PytestComparison {
    pub(crate) verdict: WorkloadVerdict,
    pub(crate) comparison_digest: String,
    pub(crate) baseline_revision: String,
    pub(crate) candidate_revision: String,
    pub(crate) baseline_digests: InputDigests,
    pub(crate) candidate_digests: InputDigests,
    pub(crate) baseline_total: usize,
    pub(crate) baseline_passed: usize,
    pub(crate) baseline_skipped: usize,
    pub(crate) candidate_total: usize,
    pub(crate) candidate_passed: usize,
    pub(crate) candidate_skipped: usize,
    pub(crate) missing_cases: Vec<CaseDelta>,
    pub(crate) added_cases: Vec<CaseDelta>,
    pub(crate) new_skips: Vec<OutcomeIssue>,
    pub(crate) resolved_skips: Vec<OutcomeIssue>,
    pub(crate) failures: Vec<OutcomeIssue>,
    pub(crate) errors: Vec<OutcomeIssue>,
    pub(crate) reconciled_sklearn_pairs: Vec<SklearnReconciledPair>,
    pub(crate) distinct_constructor_changes: Vec<ConstructorTriple>,
    pub(crate) ambiguous_matches: Vec<AmbiguousSklearnMatch>,
    pub(crate) changed_source_blobs: Vec<ChangedSourceBlob>,
    pub(crate) assertion_equivalence_disclaimer: String,
}

/// Durable finish record stored in the ledger journal once `finish` succeeds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PytestFinishRecord {
    pub(crate) verdict: WorkloadVerdict,
    pub(crate) comparison: PytestComparison,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) acknowledgement: Option<WorkloadAcknowledgement>,
}

type SklearnKey = (String, String, String);
type SklearnBuckets<'a> = BTreeMap<SklearnKey, Vec<(&'a PytestCaseSnapshot, SklearnId)>>;

struct ExactMatchResult<'a> {
    new_skips: Vec<OutcomeIssue>,
    resolved_skips: Vec<OutcomeIssue>,
    failures: Vec<OutcomeIssue>,
    errors: Vec<OutcomeIssue>,
    unmatched_base: Vec<&'a PytestCaseSnapshot>,
    unmatched_cand: Vec<&'a PytestCaseSnapshot>,
}

struct SklearnReconcileResult<'a> {
    pairs: Vec<SklearnReconciledPair>,
    triples: Vec<ConstructorTriple>,
    ambiguous: Vec<AmbiguousSklearnMatch>,
    plain_missing: Vec<&'a PytestCaseSnapshot>,
    plain_added: Vec<&'a PytestCaseSnapshot>,
}

/// Compares baseline and candidate capture snapshots along with changed test/config Git blobs.
pub(crate) fn compare_snapshots(
    baseline: &PytestCaptureSnapshot,
    candidate: &PytestCaptureSnapshot,
    mut changed_source_blobs: Vec<ChangedSourceBlob>,
) -> PytestComparison {
    changed_source_blobs.sort();
    changed_source_blobs.dedup();

    let mut exact = match_exact_identities(&baseline.cases, &candidate.cases);
    let reconciled = reconcile_sklearn_cases(
        exact.unmatched_base,
        exact.unmatched_cand,
        &mut exact.new_skips,
        &mut exact.resolved_skips,
        &mut exact.failures,
        &mut exact.errors,
    );

    for added in &reconciled.plain_added {
        record_candidate_bad_outcome(None, added, &mut exact.failures, &mut exact.errors);
    }

    let missing_cases = aggregate_deltas(&reconciled.plain_missing);
    let added_cases = aggregate_deltas(&reconciled.plain_added);
    exact.new_skips.sort();
    exact.resolved_skips.sort();
    exact.failures.sort();
    exact.errors.sort();

    let verdict = if !missing_cases.is_empty()
        || !exact.new_skips.is_empty()
        || !exact.failures.is_empty()
        || !exact.errors.is_empty()
        || !reconciled.ambiguous.is_empty()
    {
        WorkloadVerdict::HardBlocked
    } else if !reconciled.triples.is_empty() || !changed_source_blobs.is_empty() {
        WorkloadVerdict::ReviewRequired
    } else {
        WorkloadVerdict::UnchangedWorkload
    };

    let comparison_digest = canonical_comparison_digest(&DigestBasis {
        baseline_revision: &baseline.revision,
        candidate_revision: &candidate.revision,
        baseline_digests: &baseline.input_digests,
        candidate_digests: &candidate.input_digests,
        missing_cases: &missing_cases,
        added_cases: &added_cases,
        new_skips: &exact.new_skips,
        resolved_skips: &exact.resolved_skips,
        failures: &exact.failures,
        errors: &exact.errors,
        reconciled_sklearn_pairs: &reconciled.pairs,
        distinct_constructor_changes: &reconciled.triples,
        ambiguous_matches: &reconciled.ambiguous,
        changed_source_blobs: &changed_source_blobs,
    });

    PytestComparison {
        verdict,
        comparison_digest,
        baseline_revision: baseline.revision.clone(),
        candidate_revision: candidate.revision.clone(),
        baseline_digests: baseline.input_digests.clone(),
        candidate_digests: candidate.input_digests.clone(),
        baseline_total: baseline.total_cases,
        baseline_passed: baseline.passed,
        baseline_skipped: baseline.skipped,
        candidate_total: candidate.total_cases,
        candidate_passed: candidate.passed,
        candidate_skipped: candidate.skipped,
        missing_cases,
        added_cases,
        new_skips: exact.new_skips,
        resolved_skips: exact.resolved_skips,
        failures: exact.failures,
        errors: exact.errors,
        reconciled_sklearn_pairs: reconciled.pairs,
        distinct_constructor_changes: reconciled.triples,
        ambiguous_matches: reconciled.ambiguous,
        changed_source_blobs,
        assertion_equivalence_disclaimer: ASSERTION_EQUIVALENCE_DISCLAIMER.to_owned(),
    }
}

fn match_exact_identities<'a>(
    baseline: &'a [PytestCaseSnapshot],
    candidate: &'a [PytestCaseSnapshot],
) -> ExactMatchResult<'a> {
    let mut base_by_id: BTreeMap<(String, String), Vec<&'a PytestCaseSnapshot>> = BTreeMap::new();
    for case in baseline {
        base_by_id
            .entry((case.classname.clone(), case.name.clone()))
            .or_default()
            .push(case);
    }
    let mut cand_by_id: BTreeMap<(String, String), Vec<&'a PytestCaseSnapshot>> = BTreeMap::new();
    for case in candidate {
        cand_by_id
            .entry((case.classname.clone(), case.name.clone()))
            .or_default()
            .push(case);
    }

    let mut result = ExactMatchResult {
        new_skips: Vec::new(),
        resolved_skips: Vec::new(),
        failures: Vec::new(),
        errors: Vec::new(),
        unmatched_base: Vec::new(),
        unmatched_cand: Vec::new(),
    };
    let all_ids: BTreeSet<(String, String)> = base_by_id
        .keys()
        .chain(cand_by_id.keys())
        .cloned()
        .collect();

    for key in all_ids {
        let mut b_list = base_by_id.remove(&key).unwrap_or_default();
        let mut c_list = cand_by_id.remove(&key).unwrap_or_default();
        sort_instances(&mut b_list);
        sort_instances(&mut c_list);

        let mut b_rem = Vec::new();
        let mut c_used = vec![false; c_list.len()];
        for b in &b_list {
            if let Some(pos) = c_list
                .iter()
                .enumerate()
                .position(|(idx, c)| !c_used[idx] && c.outcome == b.outcome)
            {
                c_used[pos] = true;
                record_candidate_bad_outcome(
                    Some(b.outcome),
                    c_list[pos],
                    &mut result.failures,
                    &mut result.errors,
                );
            } else {
                b_rem.push(*b);
            }
        }
        let mut c_rem: Vec<&'a PytestCaseSnapshot> = c_list
            .into_iter()
            .enumerate()
            .filter_map(|(idx, c)| (!c_used[idx]).then_some(c))
            .collect();

        let pair_count = b_rem.len().min(c_rem.len());
        for idx in 0..pair_count {
            record_transition(
                b_rem[idx],
                c_rem[idx],
                &mut result.new_skips,
                &mut result.resolved_skips,
                &mut result.failures,
                &mut result.errors,
            );
        }
        result.unmatched_base.extend(b_rem.drain(pair_count..));
        result.unmatched_cand.extend(c_rem.drain(pair_count..));
    }
    result
}

fn reconcile_sklearn_cases<'a>(
    unmatched_base: Vec<&'a PytestCaseSnapshot>,
    unmatched_cand: Vec<&'a PytestCaseSnapshot>,
    new_skips: &mut Vec<OutcomeIssue>,
    resolved_skips: &mut Vec<OutcomeIssue>,
    failures: &mut Vec<OutcomeIssue>,
    errors: &mut Vec<OutcomeIssue>,
) -> SklearnReconcileResult<'a> {
    let mut base_sklearn: SklearnBuckets<'a> = BTreeMap::new();
    let mut cand_sklearn: SklearnBuckets<'a> = BTreeMap::new();
    let mut plain_missing: Vec<&'a PytestCaseSnapshot> = Vec::new();
    let mut plain_added: Vec<&'a PytestCaseSnapshot> = Vec::new();

    for b in unmatched_base {
        if let Some(parsed) = parse_sklearn_check_id(&b.name) {
            base_sklearn
                .entry((
                    b.classname.clone(),
                    parsed.estimator_class.clone(),
                    parsed.check_suffix.clone(),
                ))
                .or_default()
                .push((b, parsed));
        } else {
            plain_missing.push(b);
        }
    }
    for c in unmatched_cand {
        if let Some(parsed) = parse_sklearn_check_id(&c.name) {
            cand_sklearn
                .entry((
                    c.classname.clone(),
                    parsed.estimator_class.clone(),
                    parsed.check_suffix.clone(),
                ))
                .or_default()
                .push((c, parsed));
        } else {
            plain_added.push(c);
        }
    }

    let mut pairs = Vec::new();
    let mut distinct_triples: BTreeSet<ConstructorTriple> = BTreeSet::new();
    let mut ambiguous = Vec::new();
    let sklearn_keys: BTreeSet<SklearnKey> = base_sklearn
        .keys()
        .chain(cand_sklearn.keys())
        .cloned()
        .collect();

    for key in sklearn_keys {
        let b_entries = base_sklearn.remove(&key).unwrap_or_default();
        let c_entries = cand_sklearn.remove(&key).unwrap_or_default();
        match (b_entries.len(), c_entries.len()) {
            (1, 1) => {
                let (b_case, b_id) = &b_entries[0];
                let (c_case, c_id) = &c_entries[0];
                pairs.push(SklearnReconciledPair {
                    classname: key.0.clone(),
                    estimator_class: key.1.clone(),
                    check_suffix: key.2.clone(),
                    old_id: b_case.name.clone(),
                    new_id: c_case.name.clone(),
                    old_constructor: b_id.constructor.clone(),
                    new_constructor: c_id.constructor.clone(),
                });
                distinct_triples.insert(ConstructorTriple {
                    estimator_class: key.1,
                    old_constructor: b_id.constructor.clone(),
                    new_constructor: c_id.constructor.clone(),
                });
                record_transition(b_case, c_case, new_skips, resolved_skips, failures, errors);
            }
            (b_len, c_len) if b_len > 0 && c_len > 0 => {
                let mut old_ids: Vec<String> =
                    b_entries.iter().map(|(c, _)| c.name.clone()).collect();
                let mut new_ids: Vec<String> =
                    c_entries.iter().map(|(c, _)| c.name.clone()).collect();
                old_ids.sort();
                new_ids.sort();
                ambiguous.push(AmbiguousSklearnMatch {
                    classname: key.0,
                    estimator_class: key.1,
                    check_suffix: key.2,
                    old_ids,
                    new_ids,
                });
            }
            _ => {
                for (b_case, _) in b_entries {
                    plain_missing.push(b_case);
                }
                for (c_case, _) in c_entries {
                    plain_added.push(c_case);
                }
            }
        }
    }
    pairs.sort();
    ambiguous.sort();
    SklearnReconcileResult {
        pairs,
        triples: distinct_triples.into_iter().collect(),
        ambiguous,
        plain_missing,
        plain_added,
    }
}

/// Collects changed test, `conftest.py`, and pytest/Hypothesis config blobs between `base` and
/// `head` using Git tree diff without touching the working tree.
pub(crate) fn collect_changed_test_blobs(
    repo_top: &Path,
    base: &str,
    head: &str,
) -> Result<Vec<ChangedSourceBlob>> {
    if base == head {
        return Ok(Vec::new());
    }
    let raw = crate::git::output(
        repo_top,
        &[
            "diff-tree",
            "-r",
            "--no-commit-id",
            "--raw",
            "--no-renames",
            base,
            head,
        ],
    )?;
    let mut blobs = Vec::new();
    for line in raw.lines() {
        let Some((meta, path)) = line.split_once('\t') else {
            continue;
        };
        let normalized = path.trim().replace('\\', "/");
        if !is_test_or_config_path(&normalized) {
            continue;
        }
        let parts: Vec<&str> = meta.trim_start_matches(':').split_whitespace().collect();
        if parts.len() < 5 {
            continue;
        }
        blobs.push(ChangedSourceBlob {
            path: normalized,
            status: parts[4].to_owned(),
            old_blob: parts[2].to_owned(),
            new_blob: parts[3].to_owned(),
        });
    }
    blobs.sort();
    Ok(blobs)
}

fn is_test_or_config_path(path: &str) -> bool {
    if path.starts_with("tests/") || path.contains("/tests/") {
        return true;
    }
    let basename = path.rsplit('/').next().unwrap_or(path);
    let is_py = Path::new(basename)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("py"));
    matches!(
        basename,
        "conftest.py" | "pyproject.toml" | "pytest.ini" | "setup.cfg" | "tox.ini"
    ) || (basename.starts_with("test_") && is_py)
        || basename.ends_with("_test.py")
}

struct SklearnId {
    estimator_class: String,
    constructor: String,
    check_suffix: String,
}

fn parse_sklearn_check_id(name: &str) -> Option<SklearnId> {
    let inner = name
        .strip_prefix("test_estimator_passes_sklearn_checks[")?
        .strip_suffix(']')?;
    let open_paren = inner.find('(')?;
    let estimator_class = &inner[..open_paren];
    if estimator_class.is_empty()
        || !estimator_class
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    {
        return None;
    }
    let mut depth = 0usize;
    let mut close_paren = None;
    for (offset, ch) in inner[open_paren..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    close_paren = Some(open_paren + offset);
                    break;
                }
            }
            _ => {}
        }
    }
    let close_idx = close_paren?;
    let rest = &inner[close_idx + 1..];
    let check_suffix = rest.strip_prefix("-check_")?;
    Some(SklearnId {
        estimator_class: estimator_class.to_owned(),
        constructor: inner[..=close_idx].to_owned(),
        check_suffix: format!("check_{check_suffix}"),
    })
}

fn sort_instances(list: &mut Vec<&PytestCaseSnapshot>) {
    list.sort_by(|left, right| {
        left.outcome
            .cmp(&right.outcome)
            .then_with(|| left.skip_reason.cmp(&right.skip_reason))
    });
}

fn record_candidate_bad_outcome(
    before: Option<CaseOutcome>,
    candidate: &PytestCaseSnapshot,
    failures: &mut Vec<OutcomeIssue>,
    errors: &mut Vec<OutcomeIssue>,
) {
    match candidate.outcome {
        CaseOutcome::Failure => failures.push(OutcomeIssue {
            classname: candidate.classname.clone(),
            name: candidate.name.clone(),
            before,
            after: CaseOutcome::Failure,
            skip_reason: None,
        }),
        CaseOutcome::Error => errors.push(OutcomeIssue {
            classname: candidate.classname.clone(),
            name: candidate.name.clone(),
            before,
            after: CaseOutcome::Error,
            skip_reason: None,
        }),
        CaseOutcome::Passed | CaseOutcome::Skipped => {}
    }
}

fn record_transition(
    before: &PytestCaseSnapshot,
    after: &PytestCaseSnapshot,
    new_skips: &mut Vec<OutcomeIssue>,
    resolved_skips: &mut Vec<OutcomeIssue>,
    failures: &mut Vec<OutcomeIssue>,
    errors: &mut Vec<OutcomeIssue>,
) {
    record_candidate_bad_outcome(Some(before.outcome), after, failures, errors);
    match (before.outcome, after.outcome) {
        (CaseOutcome::Passed, CaseOutcome::Skipped) => new_skips.push(OutcomeIssue {
            classname: after.classname.clone(),
            name: after.name.clone(),
            before: Some(CaseOutcome::Passed),
            after: CaseOutcome::Skipped,
            skip_reason: after.skip_reason.clone(),
        }),
        (CaseOutcome::Skipped, CaseOutcome::Passed) => resolved_skips.push(OutcomeIssue {
            classname: after.classname.clone(),
            name: after.name.clone(),
            before: Some(CaseOutcome::Skipped),
            after: CaseOutcome::Passed,
            skip_reason: before.skip_reason.clone(),
        }),
        _ => {}
    }
}

fn aggregate_deltas(cases: &[&PytestCaseSnapshot]) -> Vec<CaseDelta> {
    let mut counts: BTreeMap<(String, String, CaseOutcome), usize> = BTreeMap::new();
    for case in cases {
        *counts
            .entry((case.classname.clone(), case.name.clone(), case.outcome))
            .or_insert(0) += 1;
    }
    counts
        .into_iter()
        .map(|((classname, name, outcome), count)| CaseDelta {
            classname,
            name,
            count,
            outcome,
        })
        .collect()
}

#[derive(Serialize)]
struct DigestBasis<'a> {
    baseline_revision: &'a str,
    candidate_revision: &'a str,
    baseline_digests: &'a InputDigests,
    candidate_digests: &'a InputDigests,
    missing_cases: &'a [CaseDelta],
    added_cases: &'a [CaseDelta],
    new_skips: &'a [OutcomeIssue],
    resolved_skips: &'a [OutcomeIssue],
    failures: &'a [OutcomeIssue],
    errors: &'a [OutcomeIssue],
    reconciled_sklearn_pairs: &'a [SklearnReconciledPair],
    distinct_constructor_changes: &'a [ConstructorTriple],
    ambiguous_matches: &'a [AmbiguousSklearnMatch],
    changed_source_blobs: &'a [ChangedSourceBlob],
}

fn canonical_comparison_digest(basis: &DigestBasis<'_>) -> String {
    let encoded = serde_json::to_vec(basis).expect("comparison digest basis always serializes");
    format!("{:x}", Sha256::digest(&encoded))
}
