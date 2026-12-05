//! Reads a recorded pytest run from a versioned capture manifest without running pytest.
//!
//! A version 1 manifest is UTF-8 JSON:
//!
//! ```json
//! {"version": 1, "revision": "<full git SHA>", "mode": "serial",
//!  "junit": {"path": "reports/run.xml", "sha256": "<hex digest>"},
//!  "log": {"path": "reports/run.txt", "sha256": "<hex digest>"}}
//! ```
//!
//! Paths resolve relative to the manifest directory and must not escape it. Digests bind exact
//! bytes before any parsing or persistence. XML parsing is strict and in-tree, rejecting
//! `DOCTYPE`, external entities, malformed tags, and negative or non-finite durations.

use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

/// The only manifest version this build reads.
const PYTEST_CAPTURE_VERSION: u32 = 1;
/// Scale factor from decimal seconds to integer nanoseconds for order-independent summation.
const NANOS_PER_SECOND: u128 = 1_000_000_000;

/// Caller-declared execution mode of a pytest capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CaptureMode {
    Serial,
    Parallel,
    Unknown,
}

impl CaptureMode {
    /// Lowercase text label for presentation.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Serial => "serial",
            Self::Parallel => "parallel",
            Self::Unknown => "unknown",
        }
    }
}

/// Outcome of one recorded `JUnit` test case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CaseOutcome {
    Passed,
    Skipped,
    Failure,
    Error,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    revision: String,
    mode: CaptureMode,
    junit: FileReference,
    #[serde(default)]
    log: Option<FileReference>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileReference {
    path: String,
    sha256: String,
}

/// Verified input byte digests recorded for a pytest capture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct InputDigests {
    pub(crate) junit_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) log_sha256: Option<String>,
}

/// Optional phase durations joined from a pytest `--durations` log for one unambiguous node.
#[expect(
    clippy::struct_field_names,
    reason = "JSON schema explicitly labels every phase field with its unit suffix"
)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct NodePhases {
    pub(crate) setup_seconds: Option<f64>,
    pub(crate) call_seconds: Option<f64>,
    pub(crate) teardown_seconds: Option<f64>,
}

/// Summary of pytest log phase coverage and suppressed short durations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct PhaseSummary {
    pub(crate) completeness: String,
    pub(crate) matched_nodes: usize,
    pub(crate) hidden_durations_count: Option<usize>,
    pub(crate) hidden_durations_threshold_seconds: Option<f64>,
}

/// Parsed Hypothesis statistics for one named test section from a pytest log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct HypothesisSection {
    pub(crate) node_id: String,
    pub(crate) usable: bool,
    pub(crate) phase: Option<String>,
    pub(crate) phase_seconds: Option<f64>,
    pub(crate) runtime_range: Option<String>,
    pub(crate) data_generation_range: Option<String>,
    pub(crate) passing: Option<u64>,
    pub(crate) failing: Option<u64>,
    pub(crate) invalid: Option<u64>,
    pub(crate) invalid_share: Option<f64>,
    pub(crate) stop_reason: Option<String>,
}

/// Aggregated Hypothesis statistics parsed from a pytest text log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct HypothesisSummary {
    pub(crate) source: String,
    pub(crate) sections: Vec<HypothesisSection>,
}

/// One test case of the captured `JUnit` report, named exactly as pytest wrote it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct PytestCase {
    pub(crate) classname: String,
    pub(crate) name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) file: Option<String>,
    pub(crate) seconds: f64,
    pub(crate) outcome: CaseOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) skip_reason: Option<String>,
}

/// Aggregated measured cost for one resolved Python file or unresolved classname group.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct PytestModuleCost {
    pub(crate) module: String,
    pub(crate) resolved: bool,
    pub(crate) seconds: f64,
    pub(crate) cases: usize,
    pub(crate) share: Option<f64>,
}

/// Measured cost for one individual `JUnit` test case node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct PytestNodeCost {
    pub(crate) node_id: String,
    pub(crate) module: String,
    pub(crate) resolved: bool,
    pub(crate) classname: String,
    pub(crate) name: String,
    pub(crate) outcome: CaseOutcome,
    pub(crate) seconds: f64,
    pub(crate) share: Option<f64>,
    pub(crate) phases: Option<NodePhases>,
}

/// The recorded pytest run that `xpd optimize --pytest-capture` reports.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct PytestCapture {
    pub(crate) version: u32,
    pub(crate) revision: String,
    pub(crate) mode: CaptureMode,
    pub(crate) input_digests: InputDigests,
    pub(crate) total_cases: usize,
    pub(crate) passed: usize,
    pub(crate) skipped: usize,
    pub(crate) failures: usize,
    pub(crate) errors: usize,
    pub(crate) total_case_seconds: f64,
    pub(crate) suite_elapsed_seconds: Option<f64>,
    pub(crate) suite_elapsed_source: Option<String>,
    pub(crate) unattributed_seconds: Option<f64>,
    pub(crate) modules: Vec<PytestModuleCost>,
    pub(crate) nodes: Vec<PytestNodeCost>,
    pub(crate) phases: PhaseSummary,
    pub(crate) hypothesis: HypothesisSummary,
    pub(crate) warnings: Vec<String>,
    pub(crate) cases: Vec<PytestCase>,
}

/// Compact durable baseline record persisted in the ledger journal across restarts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PytestCaseSnapshot {
    pub(crate) classname: String,
    pub(crate) name: String,
    pub(crate) outcome: CaseOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) skip_reason: Option<String>,
}

/// Verified capture snapshot persisted inside a durable optimize run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PytestCaptureSnapshot {
    pub(crate) version: u32,
    pub(crate) revision: String,
    pub(crate) mode: CaptureMode,
    pub(crate) input_digests: InputDigests,
    pub(crate) total_cases: usize,
    pub(crate) passed: usize,
    pub(crate) skipped: usize,
    pub(crate) failures: usize,
    pub(crate) errors: usize,
    pub(crate) cases: Vec<PytestCaseSnapshot>,
}

impl PytestCapture {
    /// Converts this verified capture into its compact durable comparison snapshot.
    pub(crate) fn snapshot(&self) -> PytestCaptureSnapshot {
        let mut cases: Vec<PytestCaseSnapshot> = self
            .cases
            .iter()
            .map(|case| PytestCaseSnapshot {
                classname: case.classname.clone(),
                name: case.name.clone(),
                outcome: case.outcome,
                skip_reason: case.skip_reason.clone(),
            })
            .collect();
        cases.sort_by(|left, right| {
            left.classname
                .cmp(&right.classname)
                .then_with(|| left.name.cmp(&right.name))
                .then_with(|| left.outcome.cmp(&right.outcome))
                .then_with(|| left.skip_reason.cmp(&right.skip_reason))
        });
        PytestCaptureSnapshot {
            version: self.version,
            revision: self.revision.clone(),
            mode: self.mode,
            input_digests: self.input_digests.clone(),
            total_cases: self.total_cases,
            passed: self.passed,
            skipped: self.skipped,
            failures: self.failures,
            errors: self.errors,
            cases,
        }
    }
}

/// Reads and validates the manifest at `manifest_path`, resolving modules under `search_roots`.
pub(crate) fn read_pytest_capture(
    manifest_path: &Path,
    search_roots: &[PathBuf],
) -> Result<PytestCapture> {
    let text = std::fs::read_to_string(manifest_path).with_context(|| {
        format!(
            "pytest capture: cannot read manifest {}",
            manifest_path.display()
        )
    })?;
    let manifest: Manifest = serde_json::from_str(&text).with_context(|| {
        format!(
            "pytest capture: manifest {} is not valid",
            manifest_path.display()
        )
    })?;
    ensure!(
        manifest.version == PYTEST_CAPTURE_VERSION,
        "pytest capture: manifest version {} is not supported (expected {PYTEST_CAPTURE_VERSION})",
        manifest.version
    );
    let revision = manifest.revision.trim().to_owned();
    ensure!(
        (revision.len() == 40 || revision.len() == 64)
            && revision.chars().all(|ch| ch.is_ascii_hexdigit()),
        "pytest capture: manifest revision {:?} must be a full hexadecimal git SHA",
        manifest.revision
    );
    let base_dir = manifest_path.parent().unwrap_or_else(|| Path::new("."));
    let base_canon = std::fs::canonicalize(base_dir).with_context(|| {
        format!(
            "pytest capture: cannot resolve manifest directory {}",
            base_dir.display()
        )
    })?;

    let (junit_path, junit_bytes, junit_sha256) =
        read_verified_file(&base_canon, &manifest.junit, "junit")?;
    let junit_xml = std::str::from_utf8(&junit_bytes).with_context(|| {
        format!(
            "pytest capture: JUnit XML {} is not UTF-8",
            junit_path.display()
        )
    })?;
    let parsed_xml = parse_junit_xml(junit_xml)
        .with_context(|| format!("pytest capture: cannot parse {}", junit_path.display()))?;

    let (parsed_log, log_sha256) = match &manifest.log {
        Some(log_ref) => {
            let (log_path, log_bytes, digest) = read_verified_file(&base_canon, log_ref, "log")?;
            let log_text = std::str::from_utf8(&log_bytes).with_context(|| {
                format!(
                    "pytest capture: pytest log {} is not UTF-8",
                    log_path.display()
                )
            })?;
            if manifest.mode == CaptureMode::Serial && log_shows_parallel_xdist(log_text) {
                bail!(
                    "pytest capture: contradictory mode in {}: manifest declares serial but log {} shows parallel xdist workers",
                    manifest_path.display(),
                    log_path.display()
                );
            }
            (Some(parse_pytest_log(log_text)), Some(digest))
        }
        None => (None, None),
    };

    Ok(assemble_capture(
        manifest.version,
        revision,
        manifest.mode,
        InputDigests {
            junit_sha256,
            log_sha256,
        },
        parsed_xml,
        parsed_log,
        search_roots,
    ))
}

fn assemble_capture(
    version: u32,
    revision: String,
    mode: CaptureMode,
    input_digests: InputDigests,
    parsed_xml: ParsedXml,
    parsed_log: Option<ParsedLog>,
    search_roots: &[PathBuf],
) -> PytestCapture {
    let mut warnings = Vec::new();
    let (suite_elapsed_seconds, suite_elapsed_source) =
        choose_suite_elapsed(parsed_log.as_ref(), parsed_xml.outer_elapsed, &mut warnings);

    let roots = expand_search_roots(search_roots);
    let mut resolved_cases: Vec<ResolvedCase> = parsed_xml
        .cases
        .into_iter()
        .map(|raw| {
            let (module, resolved, node_id) =
                resolve_case_location(raw.file.as_deref(), &raw.classname, &raw.name, &roots);
            ResolvedCase {
                raw,
                module,
                resolved,
                node_id,
            }
        })
        .collect();

    let agg = aggregate_resolved_cases(&resolved_cases);
    let total_case_seconds = nanos_to_seconds(agg.total_nanos);
    let serial_denominator = choose_serial_denominator(mode, suite_elapsed_seconds, &mut warnings);
    let unattributed_seconds = serial_denominator.map(|elapsed| {
        let diff = elapsed - total_case_seconds;
        if diff < 0.0 {
            warnings.push(format!(
                "sum of case times ({total_case_seconds:.3}s) exceeds suite elapsed ({elapsed:.3}s); unattributed time clamped to 0"
            ));
            0.0
        } else {
            diff
        }
    });

    let modules = build_module_costs(agg.module_buckets, serial_denominator);
    let (nodes, matched_phase_nodes) = build_node_costs(
        &resolved_cases,
        &agg.node_multiplicity,
        parsed_log.as_ref(),
        serial_denominator,
        &mut warnings,
    );
    let phases = build_phase_summary(parsed_log.as_ref(), matched_phase_nodes);
    let hypothesis = build_hypothesis_summary(parsed_log);
    let cases = finalize_cases(&mut resolved_cases);

    PytestCapture {
        version,
        revision,
        mode,
        input_digests,
        total_cases: cases.len(),
        passed: agg.passed,
        skipped: agg.skipped,
        failures: agg.failures,
        errors: agg.errors,
        total_case_seconds,
        suite_elapsed_seconds,
        suite_elapsed_source,
        unattributed_seconds,
        modules,
        nodes,
        phases,
        hypothesis,
        warnings,
        cases,
    }
}

fn choose_suite_elapsed(
    parsed_log: Option<&ParsedLog>,
    outer_elapsed: OuterElapsed,
    warnings: &mut Vec<String>,
) -> (Option<f64>, Option<String>) {
    if let Some(elapsed) = parsed_log.and_then(|log| log.elapsed_seconds) {
        return (Some(elapsed), Some("pytest_log".to_owned()));
    }
    match outer_elapsed {
        OuterElapsed::Unambiguous(elapsed) if elapsed > 0.0 => {
            (Some(elapsed), Some("junit_testsuite".to_owned()))
        }
        OuterElapsed::Ambiguous => {
            warnings.push(
                "multiple top-level JUnit testsuites without a pytest log elapsed summary; suite_elapsed_seconds left null".to_owned(),
            );
            (None, None)
        }
        OuterElapsed::Unambiguous(_) | OuterElapsed::Missing => (None, None),
    }
}

fn choose_serial_denominator(
    mode: CaptureMode,
    suite_elapsed_seconds: Option<f64>,
    warnings: &mut Vec<String>,
) -> Option<f64> {
    match (mode, suite_elapsed_seconds) {
        (CaptureMode::Serial, Some(elapsed)) if elapsed > 0.0 => Some(elapsed),
        (CaptureMode::Parallel, _) => {
            warnings.push(
                "parallel mode reports worker-time totals; serial wall share and unattributed time are null".to_owned(),
            );
            None
        }
        (CaptureMode::Unknown, _) => {
            warnings.push(
                "unknown mode reports worker-time totals; serial wall share and unattributed time are null".to_owned(),
            );
            None
        }
        (CaptureMode::Serial, _) => {
            warnings.push(
                "serial denominator is missing, zero, or ambiguous; wall share and unattributed time are null".to_owned(),
            );
            None
        }
    }
}

struct CaseAggregation {
    total_nanos: u128,
    passed: usize,
    skipped: usize,
    failures: usize,
    errors: usize,
    module_buckets: BTreeMap<(String, bool), (u128, usize)>,
    node_multiplicity: HashMap<String, usize>,
}

fn aggregate_resolved_cases(resolved_cases: &[ResolvedCase]) -> CaseAggregation {
    let mut agg = CaseAggregation {
        total_nanos: 0,
        passed: 0,
        skipped: 0,
        failures: 0,
        errors: 0,
        module_buckets: BTreeMap::new(),
        node_multiplicity: HashMap::new(),
    };
    for item in resolved_cases {
        agg.total_nanos += item.raw.nanos;
        match item.raw.outcome {
            CaseOutcome::Passed => agg.passed += 1,
            CaseOutcome::Skipped => agg.skipped += 1,
            CaseOutcome::Failure => agg.failures += 1,
            CaseOutcome::Error => agg.errors += 1,
        }
        let bucket = agg
            .module_buckets
            .entry((item.module.clone(), item.resolved))
            .or_insert((0, 0));
        bucket.0 += item.raw.nanos;
        bucket.1 += 1;
        *agg.node_multiplicity
            .entry(item.node_id.clone())
            .or_insert(0) += 1;
    }
    agg
}

fn build_module_costs(
    buckets: BTreeMap<(String, bool), (u128, usize)>,
    serial_denominator: Option<f64>,
) -> Vec<PytestModuleCost> {
    let mut modules: Vec<PytestModuleCost> = buckets
        .into_iter()
        .map(|((module, resolved), (nanos, cases))| {
            let seconds = nanos_to_seconds(nanos);
            PytestModuleCost {
                module,
                resolved,
                seconds,
                cases,
                share: serial_denominator.map(|elapsed| seconds / elapsed),
            }
        })
        .collect();
    modules.sort_by(|left, right| {
        right
            .seconds
            .total_cmp(&left.seconds)
            .then_with(|| left.module.cmp(&right.module))
    });
    modules
}

fn build_node_costs(
    resolved_cases: &[ResolvedCase],
    node_multiplicity: &HashMap<String, usize>,
    parsed_log: Option<&ParsedLog>,
    serial_denominator: Option<f64>,
    warnings: &mut Vec<String>,
) -> (Vec<PytestNodeCost>, usize) {
    let mut matched_phase_nodes = 0usize;
    let mut ambiguous_phase_skipped = false;
    let mut nodes: Vec<PytestNodeCost> = resolved_cases
        .iter()
        .map(|item| {
            let seconds = nanos_to_seconds(item.raw.nanos);
            let phases = parsed_log.and_then(|log| {
                let entry = log.phases.get(&item.node_id)?;
                if node_multiplicity.get(&item.node_id).copied().unwrap_or(0) > 1 {
                    ambiguous_phase_skipped = true;
                    return None;
                }
                matched_phase_nodes += 1;
                Some(entry.clone())
            });
            PytestNodeCost {
                node_id: item.node_id.clone(),
                module: item.module.clone(),
                resolved: item.resolved,
                classname: item.raw.classname.clone(),
                name: item.raw.name.clone(),
                outcome: item.raw.outcome,
                seconds,
                share: serial_denominator.map(|elapsed| seconds / elapsed),
                phases,
            }
        })
        .collect();
    if ambiguous_phase_skipped {
        warnings
            .push("skipped joining log phase durations for duplicate JUnit node IDs".to_owned());
    }
    nodes.sort_by(|left, right| {
        right
            .seconds
            .total_cmp(&left.seconds)
            .then_with(|| left.node_id.cmp(&right.node_id))
            .then_with(|| left.outcome.cmp(&right.outcome))
    });
    (nodes, matched_phase_nodes)
}

fn build_phase_summary(parsed_log: Option<&ParsedLog>, matched_nodes: usize) -> PhaseSummary {
    match parsed_log {
        None => PhaseSummary {
            completeness: "missing_log".to_owned(),
            matched_nodes: 0,
            hidden_durations_count: None,
            hidden_durations_threshold_seconds: None,
        },
        Some(log) => {
            let completeness = if !log.saw_durations_section {
                "missing_durations"
            } else if log.hidden_durations_count.is_some_and(|count| count > 0) {
                "partial_hidden"
            } else {
                "complete"
            };
            PhaseSummary {
                completeness: completeness.to_owned(),
                matched_nodes,
                hidden_durations_count: log.hidden_durations_count,
                hidden_durations_threshold_seconds: log.hidden_durations_threshold_seconds,
            }
        }
    }
}

fn build_hypothesis_summary(parsed_log: Option<ParsedLog>) -> HypothesisSummary {
    match parsed_log {
        Some(mut log) => {
            log.hypothesis
                .sort_by(|left, right| left.node_id.cmp(&right.node_id));
            HypothesisSummary {
                source: "pytest_log".to_owned(),
                sections: log.hypothesis,
            }
        }
        None => HypothesisSummary {
            source: "absent".to_owned(),
            sections: Vec::new(),
        },
    }
}

fn finalize_cases(resolved_cases: &mut Vec<ResolvedCase>) -> Vec<PytestCase> {
    resolved_cases.sort_by(|left, right| {
        left.raw
            .classname
            .cmp(&right.raw.classname)
            .then_with(|| left.raw.name.cmp(&right.raw.name))
            .then_with(|| left.raw.outcome.cmp(&right.raw.outcome))
            .then_with(|| left.raw.nanos.cmp(&right.raw.nanos))
            .then_with(|| left.raw.skip_reason.cmp(&right.raw.skip_reason))
    });
    resolved_cases
        .drain(..)
        .map(|item| PytestCase {
            classname: item.raw.classname,
            name: item.raw.name,
            file: item.raw.file,
            seconds: nanos_to_seconds(item.raw.nanos),
            outcome: item.raw.outcome,
            skip_reason: item.raw.skip_reason,
        })
        .collect()
}

fn read_verified_file(
    base_canon: &Path,
    reference: &FileReference,
    label: &str,
) -> Result<(PathBuf, Vec<u8>, String)> {
    ensure!(
        reference.sha256.len() == 64 && reference.sha256.chars().all(|ch| ch.is_ascii_hexdigit()),
        "pytest capture: {label}.sha256 {:?} is not a 64-character hex digest",
        reference.sha256
    );
    let relative = Path::new(&reference.path);
    ensure!(
        !reference.path.is_empty()
            && relative
                .components()
                .all(|part| matches!(part, Component::Normal(_) | Component::CurDir)),
        "pytest capture: {label}.path {:?} must stay relative inside the manifest directory",
        reference.path
    );
    let joined = base_canon.join(relative);
    let resolved = std::fs::canonicalize(&joined).with_context(|| {
        format!(
            "pytest capture: cannot read {label} file {}",
            joined.display()
        )
    })?;
    ensure!(
        resolved.starts_with(base_canon),
        "pytest capture: {label}.path {:?} resolves outside manifest directory {}",
        reference.path,
        base_canon.display()
    );
    let bytes = std::fs::read(&resolved).with_context(|| {
        format!(
            "pytest capture: cannot read {label} file {}",
            resolved.display()
        )
    })?;
    let actual = format!("{:x}", Sha256::digest(&bytes));
    let expected = reference.sha256.to_ascii_lowercase();
    ensure!(
        actual == expected,
        "pytest capture: {label}.sha256 mismatch for {}: manifest says {}, file has {actual}",
        resolved.display(),
        reference.sha256
    );
    Ok((resolved, bytes, actual))
}

struct ResolvedCase {
    raw: RawCase,
    module: String,
    resolved: bool,
    node_id: String,
}

struct RawCase {
    classname: String,
    name: String,
    file: Option<String>,
    nanos: u128,
    outcome: CaseOutcome,
    skip_reason: Option<String>,
}

#[derive(Debug, Clone, Copy)]
enum OuterElapsed {
    Missing,
    Unambiguous(f64),
    Ambiguous,
}

struct ParsedXml {
    outer_elapsed: OuterElapsed,
    cases: Vec<RawCase>,
}

fn parse_nonnegative_seconds(raw: &str, label: &str) -> Result<(f64, u128)> {
    let trimmed = raw.trim();
    let value: f64 = trimmed
        .parse()
        .with_context(|| format!("pytest capture: invalid {label} duration {raw:?}"))?;
    ensure!(
        value.is_finite() && value >= 0.0,
        "pytest capture: negative or non-finite {label} duration {raw:?}"
    );
    let nanos = decimal_seconds_to_nanos(trimmed)
        .or_else(|| decimal_seconds_to_nanos(&format!("{value:.9}")))
        .unwrap_or(0);
    Ok((value, nanos))
}

fn decimal_seconds_to_nanos(text: &str) -> Option<u128> {
    if text.contains(['e', 'E', '+', '-']) {
        return None;
    }
    let (whole_str, frac_str) = match text.split_once('.') {
        Some((whole, frac)) => (whole, frac),
        None => (text, ""),
    };
    let whole: u128 = if whole_str.is_empty() {
        0
    } else {
        whole_str.parse().ok()?
    };
    let mut frac_nanos: u128 = 0;
    let mut scale: u128 = NANOS_PER_SECOND / 10;
    for byte in frac_str.bytes() {
        if !byte.is_ascii_digit() {
            return None;
        }
        if scale > 0 {
            frac_nanos += u128::from(byte - b'0') * scale;
            scale /= 10;
        }
    }
    whole.checked_mul(NANOS_PER_SECOND)?.checked_add(frac_nanos)
}

fn nanos_to_seconds(nanos: u128) -> f64 {
    let whole = nanos / NANOS_PER_SECOND;
    let frac = nanos % NANOS_PER_SECOND;
    format!("{whole}.{frac:09}").parse().unwrap_or(0.0)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TagClosure {
    Open,
    SelfClosing,
}

#[derive(Default)]
struct XmlState {
    stack: Vec<String>,
    root_tag: Option<String>,
    testsuites_time: Option<f64>,
    top_level_suites: Vec<Option<f64>>,
    cases: Vec<RawCase>,
    active_case: Option<RawCase>,
    capture_skip_body: bool,
    skip_body_buf: String,
}

impl XmlState {
    fn handle_closing_tag(&mut self, closing: &str) -> Result<()> {
        let close_name = closing.trim();
        ensure!(
            !close_name.is_empty(),
            "pytest capture: empty closing tag in JUnit XML"
        );
        let popped = self.stack.pop().with_context(|| {
            format!("pytest capture: unexpected closing tag </{close_name}> in JUnit XML")
        })?;
        ensure!(
            popped == close_name,
            "pytest capture: mismatched closing tag </{close_name}> for <{popped}> in JUnit XML"
        );
        if close_name == "skipped" && self.capture_skip_body {
            self.capture_skip_body = false;
            if let Some(case) = self.active_case.as_mut()
                && case.skip_reason.is_none()
            {
                let decoded = decode_xml_text(self.skip_body_buf.trim())?;
                if !decoded.is_empty() {
                    case.skip_reason = Some(decoded);
                }
            }
            self.skip_body_buf.clear();
        }
        if close_name == "testcase"
            && let Some(finished) = self.active_case.take()
        {
            self.cases.push(finished);
        }
        Ok(())
    }

    fn handle_start_tag(&mut self, raw_tag: &str) -> Result<()> {
        let trimmed_tag = raw_tag.trim_end();
        let closure = if trimmed_tag.ends_with('/') {
            TagClosure::SelfClosing
        } else {
            TagClosure::Open
        };
        let inner = if closure == TagClosure::SelfClosing {
            trimmed_tag[..trimmed_tag.len() - 1].trim_end()
        } else {
            trimmed_tag
        };
        let name_end = inner
            .find(|ch: char| ch.is_ascii_whitespace())
            .unwrap_or(inner.len());
        let tag_name = &inner[..name_end];
        ensure!(
            !tag_name.is_empty(),
            "pytest capture: empty start tag in JUnit XML"
        );
        let attrs = parse_xml_attributes(&inner[name_end..])?;

        if self.stack.is_empty() {
            ensure!(
                self.root_tag.is_none(),
                "pytest capture: multiple root elements in JUnit XML"
            );
            ensure!(
                matches!(tag_name, "testsuite" | "testsuites"),
                "pytest capture: unexpected root element <{tag_name}> in JUnit XML"
            );
            self.root_tag = Some(tag_name.to_owned());
            if tag_name == "testsuites"
                && let Some(time_raw) = attr_value(&attrs, "time")
            {
                let (secs, _) = parse_nonnegative_seconds(time_raw, "testsuites time")?;
                self.testsuites_time = Some(secs);
            } else if tag_name == "testsuite" {
                let time = attr_value(&attrs, "time")
                    .map(|raw| parse_nonnegative_seconds(raw, "testsuite time").map(|(s, _)| s))
                    .transpose()?;
                self.top_level_suites.push(time);
            }
        } else if tag_name == "testsuite" {
            let time = attr_value(&attrs, "time")
                .map(|raw| parse_nonnegative_seconds(raw, "testsuite time").map(|(s, _)| s))
                .transpose()?;
            if self.stack.len() == 1 && self.stack[0] == "testsuites" {
                self.top_level_suites.push(time);
            }
        } else if tag_name == "testcase" {
            self.start_testcase(&attrs, closure)?;
        } else if let Some(case) = self.active_case.as_mut() {
            record_case_child(
                case,
                tag_name,
                &attrs,
                closure,
                &mut self.capture_skip_body,
                &mut self.skip_body_buf,
            );
        }

        if closure == TagClosure::Open {
            self.stack.push(tag_name.to_owned());
        }
        Ok(())
    }

    fn start_testcase(&mut self, attrs: &[(&str, String)], closure: TagClosure) -> Result<()> {
        ensure!(
            self.active_case.is_none(),
            "pytest capture: nested <testcase> element in JUnit XML"
        );
        let name = attr_value(attrs, "name")
            .context("pytest capture: <testcase> missing required name attribute")?
            .to_owned();
        let classname = attr_value(attrs, "classname")
            .unwrap_or_default()
            .to_owned();
        let file = attr_value(attrs, "file")
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned);
        let nanos = match attr_value(attrs, "time") {
            Some(raw) => parse_nonnegative_seconds(raw, "testcase time")?.1,
            None => 0,
        };
        let built = RawCase {
            classname,
            name,
            file,
            nanos,
            outcome: CaseOutcome::Passed,
            skip_reason: None,
        };
        if closure == TagClosure::SelfClosing {
            self.cases.push(built);
        } else {
            self.active_case = Some(built);
        }
        Ok(())
    }
}

fn record_case_child(
    case: &mut RawCase,
    tag_name: &str,
    attrs: &[(&str, String)],
    closure: TagClosure,
    capture_skip_body: &mut bool,
    skip_body_buf: &mut String,
) {
    match tag_name {
        "error" => case.outcome = CaseOutcome::Error,
        "failure" if case.outcome != CaseOutcome::Error => {
            case.outcome = CaseOutcome::Failure;
        }
        "skipped" if matches!(case.outcome, CaseOutcome::Passed | CaseOutcome::Skipped) => {
            case.outcome = CaseOutcome::Skipped;
            if let Some(msg) = attr_value(attrs, "message")
                && !msg.is_empty()
            {
                case.skip_reason = Some(msg.to_owned());
            }
            if closure == TagClosure::Open {
                *capture_skip_body = true;
                skip_body_buf.clear();
            }
        }
        _ => {}
    }
}

fn parse_junit_xml(xml: &str) -> Result<ParsedXml> {
    let mut rest = xml.trim_start_matches('\u{feff}');
    let mut state = XmlState::default();

    while let Some(open) = rest.find('<') {
        if state.capture_skip_body {
            state.skip_body_buf.push_str(&rest[..open]);
        }
        rest = &rest[open..];
        if rest.starts_with("<!--") {
            let close = rest[4..]
                .find("-->")
                .context("pytest capture: unterminated XML comment")?;
            rest = &rest[4 + close + 3..];
            continue;
        }
        if rest.starts_with("<![CDATA[") {
            let close = rest[9..]
                .find("]]>")
                .context("pytest capture: unterminated CDATA section")?;
            if state.capture_skip_body {
                state.skip_body_buf.push_str(&rest[9..9 + close]);
            }
            rest = &rest[9 + close + 3..];
            continue;
        }
        if rest.starts_with("<?") {
            let close = rest[2..]
                .find("?>")
                .context("pytest capture: unterminated processing instruction")?;
            rest = &rest[2 + close + 2..];
            continue;
        }
        if rest.starts_with("<!") {
            bail!("pytest capture: DOCTYPE and XML entity declarations are forbidden in JUnit XML");
        }

        let tag_end = find_tag_end(rest)?;
        let raw_tag = &rest[1..tag_end];
        rest = &rest[tag_end + 1..];

        if let Some(closing) = raw_tag.strip_prefix('/') {
            state.handle_closing_tag(closing)?;
        } else {
            state.handle_start_tag(raw_tag)?;
        }
    }

    ensure!(
        state.root_tag.is_some(),
        "pytest capture: empty JUnit XML with no root testsuite"
    );
    ensure!(
        state.stack.is_empty(),
        "pytest capture: unclosed XML element <{}> in JUnit XML",
        state.stack.last().map_or("", String::as_str)
    );

    let outer_elapsed = if let Some(time) = state.testsuites_time {
        OuterElapsed::Unambiguous(time)
    } else if state.top_level_suites.len() == 1 {
        match state.top_level_suites[0] {
            Some(time) => OuterElapsed::Unambiguous(time),
            None => OuterElapsed::Missing,
        }
    } else if state.top_level_suites.len() > 1 {
        OuterElapsed::Ambiguous
    } else {
        OuterElapsed::Missing
    };

    Ok(ParsedXml {
        outer_elapsed,
        cases: state.cases,
    })
}

fn find_tag_end(rest: &str) -> Result<usize> {
    let mut quote: Option<char> = None;
    for (idx, ch) in rest.char_indices().skip(1) {
        match quote {
            Some(open) if ch == open => quote = None,
            None if matches!(ch, '"' | '\'') => quote = Some(ch),
            None if ch == '>' => return Ok(idx),
            None if ch == '<' => bail!("pytest capture: unexpected '<' inside tag in JUnit XML"),
            Some(_) | None => {}
        }
    }
    bail!("pytest capture: unterminated tag in JUnit XML")
}

fn attr_value<'a>(attrs: &'a [(&'a str, String)], key: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(name, _)| *name == key)
        .map(|(_, value)| value.as_str())
}

fn parse_xml_attributes(mut text: &str) -> Result<Vec<(&str, String)>> {
    let mut attributes = Vec::new();
    loop {
        text = text.trim_start();
        if text.is_empty() {
            return Ok(attributes);
        }
        let equals = text
            .find('=')
            .context("pytest capture: attribute without value in JUnit XML")?;
        let name = text[..equals].trim_end();
        ensure!(
            !name.is_empty() && !name.contains(char::is_whitespace),
            "pytest capture: invalid attribute name {name:?} in JUnit XML"
        );
        let after = text[equals + 1..].trim_start();
        let quote = after
            .chars()
            .next()
            .filter(|ch| matches!(ch, '"' | '\''))
            .context("pytest capture: unquoted attribute value in JUnit XML")?;
        let close = after[1..]
            .find(quote)
            .context("pytest capture: unterminated attribute value in JUnit XML")?;
        attributes.push((name, decode_xml_text(&after[1..=close])?));
        text = &after[close + 2..];
    }
}

fn decode_xml_text(raw: &str) -> Result<String> {
    let mut decoded = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        decoded.push_str(&rest[..amp]);
        let semi = rest[amp..]
            .find(';')
            .context("pytest capture: unterminated entity in JUnit XML")?;
        let entity = &rest[amp + 1..amp + semi];
        let character = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity
                .strip_prefix("#x")
                .map(|hex| u32::from_str_radix(hex, 16))
                .or_else(|| entity.strip_prefix('#').map(str::parse))
                .and_then(Result::ok)
                .and_then(char::from_u32),
        };
        decoded.push(character.with_context(|| {
            format!("pytest capture: unknown or forbidden entity &{entity}; in JUnit XML")
        })?);
        rest = &rest[amp + semi + 1..];
    }
    decoded.push_str(rest);
    Ok(decoded)
}

fn expand_search_roots(search_roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut expanded = Vec::new();
    let mut push_unique = |path: PathBuf| {
        if !expanded.contains(&path) {
            expanded.push(path);
        }
    };
    for root in search_roots {
        push_unique(root.clone());
        if let Some(parent) = root.parent()
            && !parent.as_os_str().is_empty()
        {
            push_unique(parent.to_path_buf());
        }
    }
    expanded
}

fn resolve_case_location(
    file_attr: Option<&str>,
    classname: &str,
    name: &str,
    roots: &[PathBuf],
) -> (String, bool, String) {
    if let Some(raw_file) = file_attr {
        let normalized = raw_file
            .replace('\\', "/")
            .trim_start_matches("./")
            .to_owned();
        let node_id = format!("{normalized}::{name}");
        return (normalized, true, node_id);
    }
    let parts: Vec<&str> = classname
        .split('.')
        .filter(|part| !part.is_empty())
        .collect();
    for prefix_len in (1..=parts.len()).rev() {
        let candidate = format!("{}.py", parts[..prefix_len].join("/"));
        let exists = roots.iter().any(|root| root.join(&candidate).is_file());
        if exists {
            let class_tail = &parts[prefix_len..];
            let node_id = if class_tail.is_empty() {
                format!("{candidate}::{name}")
            } else {
                format!("{candidate}::{}::{name}", class_tail.join("::"))
            };
            return (candidate, true, node_id);
        }
    }
    let module = if classname.is_empty() {
        "(unresolved)".to_owned()
    } else {
        classname.to_owned()
    };
    let node_id = format!("{module}::{name}");
    (module, false, node_id)
}

fn log_shows_parallel_xdist(log_text: &str) -> bool {
    log_text.lines().any(|line| {
        let trimmed = line.trim_start();
        if trimmed.starts_with("[gw")
            && let Some(end) = trimmed.find(']')
            && trimmed[3..end].chars().all(|ch| ch.is_ascii_digit())
            && !trimmed[3..end].is_empty()
        {
            return true;
        }
        if let Some((before, _)) = trimmed.split_once(" workers [") {
            let last_token = before.split_whitespace().last().unwrap_or("");
            if !last_token.is_empty() && last_token.chars().all(|ch| ch.is_ascii_digit()) {
                return true;
            }
        }
        false
    })
}

struct ParsedLog {
    elapsed_seconds: Option<f64>,
    saw_durations_section: bool,
    phases: HashMap<String, NodePhases>,
    hidden_durations_count: Option<usize>,
    hidden_durations_threshold_seconds: Option<f64>,
    hypothesis: Vec<HypothesisSection>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LogSection {
    Other,
    Durations,
    Hypothesis,
}

fn parse_pytest_log(log_text: &str) -> ParsedLog {
    let mut elapsed_seconds = None;
    let mut saw_durations_section = false;
    let mut phases: HashMap<String, NodePhases> = HashMap::new();
    let mut hidden_durations_count = None;
    let mut hidden_durations_threshold_seconds = None;
    let mut hypothesis: Vec<HypothesisSection> = Vec::new();
    let mut section = LogSection::Other;
    let mut current_hyp: Option<HypothesisSection> = None;

    for raw_line in log_text.lines() {
        let line = raw_line.trim_end_matches('\r');
        if is_pytest_banner(line) {
            if let Some(done) = current_hyp.take() {
                hypothesis.push(done);
            }
            if line.contains("Hypothesis Statistics") {
                section = LogSection::Hypothesis;
            } else if line.contains("slowest") && line.contains("durations") {
                section = LogSection::Durations;
                saw_durations_section = true;
            } else {
                section = LogSection::Other;
                if let Some(secs) = parse_summary_elapsed(line) {
                    elapsed_seconds = Some(secs);
                }
            }
            continue;
        }

        if let Some(secs) = parse_summary_elapsed(line) {
            elapsed_seconds = Some(secs);
        }

        match section {
            LogSection::Durations => {
                if let Some((secs, phase, node_id)) = parse_duration_line(line) {
                    let entry = phases.entry(node_id).or_insert(NodePhases {
                        setup_seconds: None,
                        call_seconds: None,
                        teardown_seconds: None,
                    });
                    match phase {
                        "setup" => entry.setup_seconds = Some(secs),
                        "call" => entry.call_seconds = Some(secs),
                        "teardown" => entry.teardown_seconds = Some(secs),
                        _ => {}
                    }
                } else if let Some((count, threshold)) = parse_hidden_durations_footer(line) {
                    hidden_durations_count = Some(count);
                    hidden_durations_threshold_seconds = Some(threshold);
                }
            }
            LogSection::Hypothesis => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if !line.starts_with(' ') && trimmed.ends_with(':') && trimmed.contains("::") {
                    if let Some(done) = current_hyp.take() {
                        hypothesis.push(done);
                    }
                    current_hyp = Some(HypothesisSection {
                        node_id: trimmed.trim_end_matches(':').to_owned(),
                        usable: false,
                        phase: None,
                        phase_seconds: None,
                        runtime_range: None,
                        data_generation_range: None,
                        passing: None,
                        failing: None,
                        invalid: None,
                        invalid_share: None,
                        stop_reason: None,
                    });
                } else if let Some(hyp) = current_hyp.as_mut() {
                    apply_hypothesis_line(hyp, trimmed);
                }
            }
            LogSection::Other => {}
        }
    }

    if let Some(done) = current_hyp.take() {
        hypothesis.push(done);
    }

    ParsedLog {
        elapsed_seconds,
        saw_durations_section,
        phases,
        hidden_durations_count,
        hidden_durations_threshold_seconds,
        hypothesis,
    }
}

fn is_pytest_banner(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with("===") && trimmed.ends_with("===") && trimmed.len() >= 10
}

fn parse_summary_elapsed(line: &str) -> Option<f64> {
    if !(line.contains(" passed")
        || line.contains(" failed")
        || line.contains(" skipped")
        || line.contains(" error"))
    {
        return None;
    }
    let idx = line.rfind(" in ")?;
    let after = &line[idx + 4..];
    let token = after.split_whitespace().next()?;
    let secs_str = token.strip_suffix('s')?;
    let secs: f64 = secs_str.parse().ok()?;
    (secs.is_finite() && secs > 0.0).then_some(secs)
}

fn parse_duration_line(line: &str) -> Option<(f64, &'static str, String)> {
    let trimmed = line.trim();
    let (dur_tok, rest) = trimmed.split_once(char::is_whitespace)?;
    let secs: f64 = dur_tok.strip_suffix('s')?.parse().ok()?;
    if !secs.is_finite() || secs < 0.0 {
        return None;
    }
    let rest = rest.trim_start();
    let (phase_tok, node_part) = rest.split_once(char::is_whitespace)?;
    let phase = match phase_tok {
        "setup" => "setup",
        "call" => "call",
        "teardown" => "teardown",
        _ => return None,
    };
    let node_id = node_part.trim();
    if node_id.is_empty() {
        return None;
    }
    Some((secs, phase, node_id.to_owned()))
}

fn parse_hidden_durations_footer(line: &str) -> Option<(usize, f64)> {
    let trimmed = line.trim().strip_prefix('(')?;
    let (count_str, after_count) = trimmed.split_once(" durations < ")?;
    let count: usize = count_str.trim().parse().ok()?;
    let (thresh_str, _) = after_count.split_once("s hidden")?;
    let threshold: f64 = thresh_str.trim().parse().ok()?;
    (threshold.is_finite() && threshold >= 0.0).then_some((count, threshold))
}

fn apply_hypothesis_line(hyp: &mut HypothesisSection, trimmed: &str) {
    let body = trimmed.strip_prefix("- ").unwrap_or(trimmed);
    if let Some(after) = body.strip_prefix("during ")
        && let Some((phase, rest)) = after.split_once(" phase (")
        && let Some((secs_str, _)) = rest.split_once(" seconds")
    {
        hyp.phase = Some(phase.trim().to_owned());
        if let Ok(secs) = secs_str.trim().parse::<f64>()
            && secs.is_finite()
            && secs >= 0.0
        {
            hyp.phase_seconds = Some(secs);
        }
        return;
    }
    if let Some(after) = body.strip_prefix("Typical runtimes:") {
        if let Some((runtime_part, rest)) = after.split_once(", of which ") {
            hyp.runtime_range = Some(runtime_part.trim().to_owned());
            if let Some((dg_part, _)) = rest.split_once(" in data generation") {
                hyp.data_generation_range = Some(dg_part.trim().to_owned());
            }
        } else {
            hyp.runtime_range = Some(after.trim().to_owned());
        }
        return;
    }
    if let Some(reason) = body.strip_prefix("Stopped because ") {
        hyp.stop_reason = Some(reason.trim().to_owned());
        return;
    }
    if body.contains(" passing, ")
        && body.contains(" failing, and ")
        && body.contains(" invalid")
        && let Some((passing, failing, invalid)) = parse_hypothesis_counts(body)
    {
        hyp.passing = Some(passing);
        hyp.failing = Some(failing);
        hyp.invalid = Some(invalid);
        let total = passing.saturating_add(failing).saturating_add(invalid);
        if total > 0 {
            let num: f64 = format!("{invalid}").parse().unwrap_or(0.0);
            let den: f64 = format!("{total}").parse().unwrap_or(1.0);
            hyp.invalid_share = Some(num / den);
            hyp.usable = true;
        }
    }
}

fn parse_hypothesis_counts(body: &str) -> Option<(u64, u64, u64)> {
    let (p_str, rest) = body.split_once(" passing, ")?;
    let (f_str, rest) = rest.split_once(" failing, and ")?;
    let (i_str, _) = rest.split_once(" invalid")?;
    Some((
        p_str.trim().parse().ok()?,
        f_str.trim().parse().ok()?,
        i_str.trim().parse().ok()?,
    ))
}
