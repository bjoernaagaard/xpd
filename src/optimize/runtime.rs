use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::venv;

const PERF_FACTS_PY: &str = include_str!("../../py/perf_facts.py");

#[derive(Debug, Clone, Deserialize, Serialize)]
pub(super) struct Environment {
    cpu_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cgroup_cpu_quota_cores: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cgroup_memory_max_bytes: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub(super) struct ComparatorCost {
    name: String,
    median_ms: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    p95_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    loaded_from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ratio_vs_candidate: Option<f64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub(super) struct Workload {
    name: String,
    median_ms: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    p95_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    min_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    runs: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    samples_ms: Option<Vec<f64>>,
    peak_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    loaded_from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    meets_target: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    comparators: Vec<ComparatorCost>,
    pub(super) functions: Vec<FunctionCost>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub(super) struct FunctionCost {
    pub(super) file: String,
    pub(super) name: String,
    line: usize,
    cpu_ms: f64,
    cumulative_cpu_ms: f64,
    pub(super) cpu_share: f64,
    calls: u64,
}

#[derive(Debug, Clone)]
pub(super) struct MeasurementReport {
    pub(super) workloads: Vec<Workload>,
    pub(super) environment: Option<Environment>,
}

#[derive(Deserialize)]
struct Measurements {
    #[serde(default)]
    workloads: Vec<Workload>,
    #[serde(default)]
    environment: Option<Environment>,
    error: Option<String>,
}

/// The timing of one workload of an `--adapter`, in milliseconds.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WorkloadTiming {
    pub(crate) name: String,
    pub(crate) median_ms: f64,
    pub(crate) p95_ms: Option<f64>,
    pub(crate) min_ms: f64,
    pub(crate) max_ms: f64,
    pub(crate) runs: usize,
    pub(crate) samples_ms: Option<Vec<f64>>,
}

/// Measures an optimize `--adapter` in `work_dir` and returns the timing of each workload, for
/// the ledger's timing gates. It shares one run of the adapter with the survey of the same tree.
pub(crate) fn measure_timings(adapter: &str, work_dir: &Path) -> Result<Vec<WorkloadTiming>> {
    let report = measure(adapter, work_dir)?;
    ensure!(
        !report.workloads.is_empty(),
        "performance adapter `{adapter}` returned no workloads to time"
    );
    Ok((report.workloads.iter())
        .map(|workload| WorkloadTiming {
            name: workload.name.clone(),
            median_ms: workload.median_ms,
            p95_ms: workload.p95_ms,
            min_ms: workload.min_ms.unwrap_or(workload.median_ms),
            max_ms: workload.max_ms.unwrap_or(workload.median_ms),
            runs: workload.runs.unwrap_or(1).max(1),
            samples_ms: workload.samples_ms.clone(),
        })
        .collect())
}

/// The tree an adapter measured: the folder, the adapter, the commit checked out and a digest
/// of the tracked changes on top of it. Files the adapter writes itself, such as `__pycache__`,
/// are untracked and leave it the same.
#[derive(Debug, Clone, PartialEq, Eq)]
struct MeasuredTree {
    folder: PathBuf,
    adapter: String,
    head: String,
    changes: String,
}

impl MeasuredTree {
    /// The tree in `work_dir`, or `None` outside a Git checkout, where nothing is reused.
    fn of(adapter: &str, work_dir: &Path) -> Option<Self> {
        let folder = work_dir.canonicalize().ok()?;
        let head = crate::git::output(&folder, &["rev-parse", "HEAD"]).ok()?;
        let diff = crate::git::output(&folder, &["diff", "HEAD", "--binary"]).ok()?;
        Some(Self {
            folder,
            adapter: adapter.to_owned(),
            head: head.trim().to_owned(),
            changes: crate::ledger::fact_cache::sha256_hex(diff.as_bytes()),
        })
    }
}

/// The adapter runs of this process, so that a gate or a start that both times a tree and
/// surveys it runs the adapter once.
static MEASURED: Mutex<Vec<(MeasuredTree, MeasurementReport)>> = Mutex::new(Vec::new());

/// Runs `adapter` in `work_dir`, or returns this process's earlier run on the same tree.
pub(super) fn measure(adapter: &str, work_dir: &Path) -> Result<MeasurementReport> {
    let tree = MeasuredTree::of(adapter, work_dir);
    if let Some(tree) = &tree
        && let Some((_, report)) = (MEASURED.lock().ok())
            .and_then(|runs| runs.iter().find(|(seen, _)| seen == tree).cloned())
    {
        return Ok(report);
    }
    let report = run_adapter(adapter, work_dir)?;
    if let Some(tree) = tree
        && let Ok(mut runs) = MEASURED.lock()
    {
        runs.push((tree, report.clone()));
    }
    Ok(report)
}

fn run_adapter(adapter: &str, work_dir: &Path) -> Result<MeasurementReport> {
    let candidate = work_dir.join(adapter);
    let mut command = if candidate.is_file() && candidate.extension().is_some_and(|ext| ext == "py")
    {
        let mut command = Command::new(venv::project_python_at(work_dir));
        command
            .arg("-c")
            .arg(PERF_FACTS_PY)
            .arg(candidate.canonicalize()?);
        command
    } else {
        let (shell, option) = if cfg!(windows) {
            ("cmd", "/C")
        } else {
            ("sh", "-c")
        };
        let mut command = Command::new(shell);
        command.args([option, adapter]);
        command
    };
    let output = command
        .current_dir(work_dir)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("could not start performance adapter `{adapter}`"))?;
    let data: Measurements = serde_json::from_slice(&output.stdout).with_context(|| {
        format!(
            "performance adapter `{adapter}` did not return measurements ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )
    })?;
    ensure!(
        data.error.is_none(),
        "performance adapter `{adapter}` failed: {}",
        data.error.unwrap_or_default()
    );
    ensure!(
        output.status.success(),
        "performance adapter `{adapter}` exited with {}",
        output.status
    );
    ensure!(
        !data.workloads.is_empty(),
        "performance adapter `{adapter}` returned no workloads"
    );
    Ok(MeasurementReport {
        workloads: data.workloads,
        environment: data.environment,
    })
}
