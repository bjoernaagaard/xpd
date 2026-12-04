use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::venv;

const PERF_FACTS_PY: &str = include_str!("../../py/perf_facts.py");

#[derive(Debug, Deserialize, Serialize)]
pub(super) struct Environment {
    cpu_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cgroup_cpu_quota_cores: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cgroup_memory_max_bytes: Option<u64>,
}

#[derive(Debug, Deserialize, Serialize)]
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

#[derive(Debug, Deserialize, Serialize)]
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

#[derive(Debug, Deserialize, Serialize)]
pub(super) struct FunctionCost {
    pub(super) file: String,
    pub(super) name: String,
    line: usize,
    cpu_ms: f64,
    cumulative_cpu_ms: f64,
    pub(super) cpu_share: f64,
    calls: u64,
}

#[derive(Debug)]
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

/// Measures an optimize `--adapter` workload in `work_dir` and returns aggregated
/// `(median_ms, p95_ms, min_ms, max_ms, runs)` for ledger timing gates.
pub(crate) fn measure_timing(
    adapter: &str,
    work_dir: &Path,
) -> Result<(f64, Option<f64>, f64, f64, usize)> {
    let report = measure(adapter, work_dir)?;
    ensure!(
        !report.workloads.is_empty(),
        "performance adapter `{adapter}` returned no workloads to time"
    );
    let mut median_ms = 0.0;
    let mut min_ms = 0.0;
    let mut max_ms = 0.0;
    let mut p95_sum = 0.0;
    let mut all_p95 = true;
    let mut min_runs = usize::MAX;
    for workload in &report.workloads {
        median_ms += workload.median_ms;
        min_ms += workload.min_ms.unwrap_or(workload.median_ms);
        max_ms += workload.max_ms.unwrap_or(workload.median_ms);
        if let Some(p95) = workload.p95_ms {
            p95_sum += p95;
        } else {
            all_p95 = false;
        }
        min_runs = min_runs.min(workload.runs.unwrap_or(1).max(1));
    }
    Ok((
        median_ms,
        all_p95.then_some(p95_sum),
        min_ms,
        max_ms,
        min_runs,
    ))
}

pub(super) fn measure(adapter: &str, work_dir: &Path) -> Result<MeasurementReport> {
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
