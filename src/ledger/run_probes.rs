//! Workspace probes, shell checks, benchmarks, and git queries for recorded ledger runs.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use anyhow::{Context, Result, ensure};
use rayon::prelude::*;

use crate::git;

use super::ChecklistOwners;
use super::chart_evidence::ChartEvidence;
use super::feature_evidence::FeatureEvidence;
use super::model_evidence::ModelEvidence;
use super::run_journal::{
    BenchTiming, JournalBench, JournalCheck, RunJournal, Timing, WorkloadSource,
};
use super::workflow_registry::{CheckDeterminismPolicy, WorkflowId};
use super::{git_repository, walk_code_files};

/// How much of the output of a failed check the journal keeps.
const OUTPUT_KEPT: usize = 1500;

/// Optional workflow-specific evidence captured during a recorded ledger survey.
#[derive(Debug, Default)]
pub(super) struct StageEvidence {
    pub(super) feature: Option<FeatureEvidence>,
    pub(super) model: Option<ModelEvidence>,
    pub(super) chart: Option<ChartEvidence>,
    /// The ids among the surveyed findings that are advice: a fix may cite one, and no stage
    /// counts one against the run.
    pub(super) advice: BTreeSet<String>,
}

/// Surveyed finding IDs with the advice among them, checklist item owners, and optional
/// workflow evidence.
pub(super) type SurveyedFindings = (BTreeSet<String>, ChecklistOwners, StageEvidence);

/// The findings and checklist owners of a run at a commit, or of the working tree for `None`.
pub(super) type SurveyProbe<'f> = &'f dyn Fn(&RunJournal, Option<&str>) -> Result<SurveyedFindings>;

/// Maps legacy finding IDs from xpd 0.55.0 to current `SipHash` finding IDs at a commit or tree.
pub(super) type Renamed<'r> =
    &'r dyn Fn(&RunJournal, Option<&str>) -> Result<BTreeMap<String, String>>;

/// Total lines across all code files under `paths`.
pub(super) fn count_lines(paths: &[PathBuf]) -> usize {
    walk_code_files(paths)
        .par_iter()
        .map(|(path, _)| fs::read_to_string(path).map_or(0, |text| text.lines().count()))
        .sum()
}

/// Counts code lines from the same commit listing used by the static survey.
pub(super) fn count_lines_at_commit(top: &Path, commit: &str, paths: &[PathBuf]) -> Result<usize> {
    let roots: Vec<_> = paths.iter().map(|path| top.join(path)).collect();
    let listing = super::gix_source::Listing::of(
        &roots,
        super::Tree {
            top: Some(top),
            shown_from: None,
        },
        Some(top),
        commit,
    )?;
    Ok(listing
        .files
        .iter()
        .filter_map(|(path, _)| listing.text(path))
        .map(|text| text.lines().count())
        .sum())
}

/// The source of a new run's baseline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StartMode {
    CleanHead,
    WorkingTree,
}

/// The tree against which a fix is judged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GateMode {
    Committed,
    WorkingTree,
    Staged,
}

pub(super) fn snapshot_working_tree(top: &Path, parent: &str, paths: &[PathBuf]) -> Result<String> {
    snapshot(top, parent, Some(paths))
}

pub(super) fn snapshot_staged(top: &Path, parent: &str) -> Result<String> {
    snapshot(top, parent, None)
}

/// Even write-tree can refresh the index's cache-tree extension, so both modes use a copy.
fn snapshot(top: &Path, parent: &str, paths: Option<&[PathBuf]>) -> Result<String> {
    let dir = resolve_git_path(top, &format!("xpd-snapshot-{}", uuid::Uuid::new_v4()))?;
    fs::create_dir(&dir)?;
    let scratch = super::Scratch(dir);
    let index = scratch.0.join("index");
    let source = resolve_git_path(top, "index")?;
    let env = [("GIT_INDEX_FILE", index.as_os_str())];
    match fs::copy(&source, &index) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if paths.is_some() {
                git::output_with(top, &["read-tree", "HEAD"], &env)?;
            }
        }
        Err(error) => {
            return Err(error).with_context(|| format!("cannot copy {}", source.display()));
        }
    }
    let message = if let Some(paths) = paths {
        git::output_with(top, &["-c", "core.hooksPath=/dev/null", "add", "-u"], &env)?;
        let additions = scratch.0.join("additions");
        let listed = Command::new("git")
            .current_dir(top)
            .envs(env)
            .args([
                "--literal-pathspecs",
                "ls-files",
                "--others",
                "--exclude-standard",
                "-z",
                "--",
            ])
            .args(paths)
            .stdout(fs::File::create(&additions)?)
            .stderr(Stdio::piped())
            .output()?;
        ensure!(
            listed.status.success(),
            "git ls-files failed: {}",
            String::from_utf8_lossy(&listed.stderr)
        );
        if additions.metadata()?.len() > 0 {
            let pathspec = format!("--pathspec-from-file={}", additions.display());
            git::output_with(
                top,
                &[
                    "--literal-pathspecs",
                    "-c",
                    "core.hooksPath=/dev/null",
                    "add",
                    "--pathspec-file-nul",
                    &pathspec,
                ],
                &env,
            )?;
        }
        "xpd working-tree snapshot"
    } else {
        "xpd staged snapshot"
    };
    let tree = git::output_with(top, &["write-tree"], &env)?;
    let commit = git::output_with(
        top,
        &[
            "commit-tree",
            tree.trim(),
            "-p",
            parent,
            "--no-gpg-sign",
            "-m",
            message,
        ],
        &[
            ("GIT_AUTHOR_NAME", "xpd".as_ref()),
            ("GIT_COMMITTER_NAME", "xpd".as_ref()),
            ("GIT_AUTHOR_EMAIL", "xpd@local".as_ref()),
            ("GIT_COMMITTER_EMAIL", "xpd@local".as_ref()),
        ],
    )?;
    Ok(commit.trim().to_owned())
}

pub(super) fn commit_tree_oid(top: &Path, commit: &str) -> Result<String> {
    Ok(
        git::output(top, &["rev-parse", &format!("{commit}^{{tree}}")])?
            .trim()
            .to_owned(),
    )
}

/// The class of machine this process runs on: its CPU model, OS and architecture. Two
/// timings of a benchmark compare only when they come from the same class.
pub(super) fn host_fingerprint() -> String {
    format!(
        "{} / {} / {}",
        cpu_model().unwrap_or_else(|| "unknown CPU".to_owned()),
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

/// The CPU model, from `/proc/cpuinfo` on Linux and `sysctl` on macOS.
fn cpu_model() -> Option<String> {
    if cfg!(target_os = "macos") {
        let output = Command::new("sysctl")
            .args(["-n", "machdep.cpu.brand_string"])
            .stdin(Stdio::null())
            .output()
            .ok()?;
        let model = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        (output.status.success() && !model.is_empty()).then_some(model)
    } else {
        model_name(&fs::read_to_string("/proc/cpuinfo").ok()?).map(str::to_owned)
    }
}

/// The value of the first `model name` line of `/proc/cpuinfo`.
fn model_name(cpuinfo: &str) -> Option<&str> {
    cpuinfo.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        (key.trim() == "model name").then(|| value.trim())
    })
}

/// Rounds a millisecond measurement to two decimal places.
fn round_ms(ms: f64) -> f64 {
    (ms * 100.0).round() / 100.0
}

/// Times a recorded workload (`--bench` command or `--adapter` spec) inside `folder`. An
/// adapter gives the timing of each workload, and the total is the sum of them.
pub(super) fn measure_workload_in(
    folder: &Path,
    source: WorkloadSource,
    command: &str,
    runs: usize,
) -> Result<BenchTiming> {
    match source {
        WorkloadSource::BenchCommand => Ok(BenchTiming {
            total: measure_bench_in(folder, command, runs)?,
            workloads: BTreeMap::new(),
        }),
        WorkloadSource::Adapter => {
            let measured = crate::optimize::runtime::measure_timings(command, folder)?;
            let workloads: BTreeMap<String, Timing> = (measured.iter())
                .map(|workload| {
                    let timing = Timing {
                        median_ms: round_ms(workload.median_ms),
                        p95_ms: workload.p95_ms.map(round_ms),
                        min_ms: round_ms(workload.min_ms),
                        max_ms: round_ms(workload.max_ms),
                        runs: workload.runs,
                        samples_ms: workload
                            .samples_ms
                            .as_ref()
                            .map(|samples| samples.iter().copied().map(round_ms).collect()),
                        unit: Some("ms".to_owned()),
                    };
                    (workload.name.clone(), timing)
                })
                .collect();
            let sum = |field: fn(&Timing) -> f64| round_ms(workloads.values().map(field).sum());
            let total = Timing {
                median_ms: sum(|t| t.median_ms),
                p95_ms: (workloads.values().map(|t| t.p95_ms).sum::<Option<f64>>()).map(round_ms),
                min_ms: sum(|t| t.min_ms),
                max_ms: sum(|t| t.max_ms),
                runs: workloads.values().map(|t| t.runs).min().unwrap_or(1),
                samples_ms: None,
                unit: Some("ms".to_owned()),
            };
            Ok(BenchTiming { total, workloads })
        }
    }
}

fn measure_bench_in(folder: &Path, command: &str, runs: usize) -> Result<Timing> {
    let runs = runs.max(1);
    let (passed, printed) = shell_check_passes_in(folder, command);
    ensure!(
        passed,
        "benchmark `{command}` failed during warmup:\n{printed}"
    );
    let mut ordered_samples = Vec::with_capacity(runs);
    for run in 1..=runs {
        let started = Instant::now();
        let (passed, printed) = shell_check_passes_in(folder, command);
        let elapsed_ms = round_ms(started.elapsed().as_secs_f64() * 1000.0);
        ensure!(
            passed,
            "benchmark `{command}` failed on run {run}/{runs}:\n{printed}"
        );
        ordered_samples.push(elapsed_ms);
    }
    let mut sorted = ordered_samples.clone();
    sorted.sort_by(f64::total_cmp);
    let mid = sorted.len() / 2;
    let median = if sorted.len() % 2 == 1 {
        sorted[mid]
    } else {
        f64::midpoint(sorted[mid - 1], sorted[mid])
    };
    let p95_idx = ((sorted.len() - 1) * 95).div_ceil(100);
    Ok(Timing {
        median_ms: round_ms(median),
        p95_ms: Some(round_ms(sorted[p95_idx])),
        min_ms: round_ms(sorted[0]),
        max_ms: round_ms(*sorted.last().expect("runs is at least 1")),
        runs,
        samples_ms: Some(ordered_samples),
        unit: Some("ms".to_owned()),
    })
}

/// Tracked files changed between `current` and `head` in `top`, memoized through Salsa.
pub(super) fn diff_changed_files(
    top: &Path,
    current: &str,
    head: &str,
) -> Result<BTreeSet<String>> {
    let key = format!("{}:{current}..{head}", top.display());
    let changed = super::salsa_db::cached_commit_diff(&key, || {
        let diff = git::output(top, &["diff", "--name-only", current, head])?;
        Ok(diff
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(|line| line.replace('\\', "/"))
            .collect())
    })?;
    Ok(changed.iter().cloned().collect())
}

pub(super) fn broken_checks_in<'a>(
    folder: &Path,
    workflow: WorkflowId,
    checks: impl IntoIterator<Item = (&'a str, bool)>,
) -> Vec<String> {
    let repeat_first =
        workflow.spec().check_determinism == CheckDeterminismPolicy::RepeatFirstStdoutHash;
    let mut broken = Vec::new();
    let mut first = None;
    for (index, (command, passed)) in checks.into_iter().enumerate() {
        if passed || (repeat_first && index == 0) {
            match check_output(folder, command) {
                Ok(output) => {
                    if passed && !output.status.success() {
                        broken.push(format!("{command}\n{}", check_text(&output)));
                    }
                    if repeat_first && index == 0 {
                        first = Some((command, output));
                    }
                }
                Err(error) => broken.push(format!("{command}\ncannot start: {error}")),
            }
        }
    }
    if broken.is_empty()
        && let Some((command, output)) = first
    {
        use sha2::{Digest as _, Sha256};

        match check_output(folder, command) {
            Ok(repeat)
                if repeat.status == output.status
                    && Sha256::digest(&repeat.stdout) == Sha256::digest(&output.stdout) => {}
            Ok(_) => broken.push(format!(
                "determinism repeat disagreed for {command}: exit status or stdout changed"
            )),
            Err(error) => broken.push(format!(
                "determinism repeat could not run {command}: {error}"
            )),
        }
    }
    broken
}

/// The git repository top folder and legacy journal path of a recorded ledger run.
pub(super) struct RunWorkspace {
    pub(super) top: PathBuf,
    pub(super) journal: PathBuf,
}

impl RunWorkspace {
    /// The repository that holds the working folder. The process moves to its top, so that
    /// the paths of the journal and the checks start there.
    pub(super) fn find(workflow: WorkflowId) -> Result<Self> {
        let top = git_repository(Path::new("."))
            .context("this folder is in no git repository, which a run needs")?;
        std::env::set_current_dir(&top)
            .with_context(|| format!("cannot enter {}", top.display()))?;
        let journal = resolve_git_path(&top, &format!("xpd-{}.json", workflow.as_str()))?;
        Ok(Self { top, journal })
    }

    /// The path of `name` in the git folder of the worktree.
    pub(super) fn git_path(&self, name: &str) -> Result<PathBuf> {
        resolve_git_path(&self.top, name)
    }

    /// Full commit hash at `HEAD`.
    pub(super) fn head(&self) -> Result<String> {
        Ok(git::output(&self.top, &["rev-parse", "HEAD"])?
            .trim()
            .to_owned())
    }

    /// Fails when a tracked file differs from the commit, since a gate measures the commit.
    pub(super) fn clean(&self) -> Result<()> {
        let changed = git::output(
            &self.top,
            &["status", "--porcelain", "--untracked-files=no"],
        )?;
        ensure!(
            changed.trim().is_empty(),
            "tracked files differ from the commit. Commit the fix first:\n{changed}"
        );
        Ok(())
    }
}

/// The path of `name` in the git folder of the worktree at `top`, which differs between linked
/// worktrees of one repository.
pub(super) fn resolve_git_path(top: &Path, name: &str) -> Result<PathBuf> {
    let path = git::output(top, &["rev-parse", "--git-path", name])?;
    Ok(top.join(path.trim()))
}

/// Whether `command` exits 0 in the working folder, with the end of what it printed.
pub(super) fn shell_check_passes(command: &str) -> (bool, String) {
    shell_check_passes_in(Path::new("."), command)
}

fn shell_check_passes_in(folder: &Path, command: &str) -> (bool, String) {
    match check_output(folder, command) {
        Ok(output) => (output.status.success(), check_text(&output)),
        Err(error) => (false, format!("cannot start: {error}")),
    }
}

fn check_output(folder: &Path, command: &str) -> std::io::Result<std::process::Output> {
    let mut shell = if cfg!(windows) {
        let mut shell = Command::new("cmd");
        shell.arg("/C");
        shell
    } else {
        let mut shell = Command::new("sh");
        shell.arg("-c");
        shell
    };
    shell
        .current_dir(folder)
        .arg(command)
        .stdin(Stdio::null())
        .output()
}

fn check_text(output: &std::process::Output) -> String {
    let mut printed = String::from_utf8_lossy(&output.stdout).into_owned();
    printed.push_str(&String::from_utf8_lossy(&output.stderr));
    let from = printed.len().saturating_sub(OUTPUT_KEPT);
    let from = (from..printed.len())
        .find(|at| printed.is_char_boundary(*at))
        .unwrap_or(printed.len());
    printed[from..].trim_end().to_owned()
}

/// Normalizes an adapter argument: when it names an existing file under `here`, stores its
/// repository-relative path so checkouts and worktrees find the same file.
fn normalize_adapter(
    workspace: &RunWorkspace,
    here: &Path,
    adapter: Option<String>,
) -> Result<Option<String>> {
    let Some(adapter) = adapter else {
        return Ok(None);
    };
    let candidate = here.join(&adapter);
    if candidate.is_file() {
        let absolute = fs::canonicalize(&candidate)
            .with_context(|| format!("cannot read adapter {adapter}"))?;
        if let Ok(below) = absolute.strip_prefix(&workspace.top) {
            return Ok(Some(below.to_string_lossy().replace('\\', "/")));
        }
    }
    Ok(Some(adapter))
}

/// Validates a `start --adapter` argument against the workflow's adapter policy.
pub(super) fn validate_start_adapter(
    workflow: WorkflowId,
    workspace: &RunWorkspace,
    here: &Path,
    adapter: Option<&str>,
) -> Result<()> {
    if workflow.spec().adapter.requires_committed_python()
        && let Some(spec) = adapter
    {
        let candidate = here.join(spec);
        let is_python = candidate
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("py"));
        let single_word = shlex::split(spec).is_some_and(|words| words.len() == 1);
        if is_python && (candidate.is_file() || single_word) {
            let file = candidate
                .canonicalize()
                .with_context(|| format!("cannot read Python adapter {spec}"))?;
            let relative = file
                .strip_prefix(&workspace.top)
                .context("recorded Python adapter must be in the repository")?;
            let relative = relative
                .to_str()
                .context("Python adapter path must be UTF-8")?;
            git::output(
                &workspace.top,
                &["cat-file", "-e", &format!("HEAD:{relative}")],
            )
            .with_context(|| format!("commit the Python adapter {relative} before starting"))?;
        }
    }
    Ok(())
}

/// Whether a module-question run tracks checklist review for all surveyed modules or only modules
/// with static findings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ModuleReviewScope {
    FindingsOnly,
    AllModules,
}

/// Measures the starting commit and constructs the initial journal for a new run.
#[expect(
    clippy::too_many_arguments,
    reason = "Start stage captures CLI flags and probes before creating the initial RunJournal."
)]
pub(super) fn build_initial_journal(
    workflow: WorkflowId,
    workspace: &RunWorkspace,
    here: &Path,
    paths: &[PathBuf],
    checks: Vec<String>,
    bench: Option<(String, usize)>,
    adapter: (Option<String>, Option<String>),
    review_scope: ModuleReviewScope,
    mode: StartMode,
    pytest_capture: Option<&Path>,
    found: SurveyProbe<'_>,
) -> Result<RunJournal> {
    if mode == StartMode::CleanHead {
        workspace.clean()?;
    }
    let paths = (paths.iter())
        .map(|path| {
            let absolute = fs::canonicalize(here.join(path))
                .with_context(|| format!("cannot read {}", path.display()))?;
            let below = absolute
                .strip_prefix(&workspace.top)
                .with_context(|| format!("{} is outside the repository", path.display()))?;
            Ok(if below.as_os_str().is_empty() {
                PathBuf::from(".")
            } else {
                below.to_path_buf()
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let (adapter, target) = adapter;
    let adapter = normalize_adapter(workspace, here, adapter)?;
    let adapter = crate::data_prep::record_target(adapter, target)?;
    let head = workspace.head()?;
    let base = match mode {
        StartMode::CleanHead => head,
        StartMode::WorkingTree => snapshot_working_tree(&workspace.top, &head, &paths)?,
    };
    let pytest_baseline = pytest_capture
        .map(
            |manifest| -> Result<crate::optimize::pytest_capture::PytestCaptureSnapshot> {
                let manifest_path = here.join(manifest);
                let mut roots: Vec<PathBuf> = paths.iter().map(|p| workspace.top.join(p)).collect();
                roots.push(workspace.top.clone());
                let capture =
                    crate::optimize::pytest_capture::read_pytest_capture(&manifest_path, &roots)?;
                ensure!(
                    capture.revision == base,
                    "pytest capture revision {} does not match baseline commit {base}",
                    capture.revision
                );
                Ok(capture.snapshot())
            },
        )
        .transpose()?;
    let lines = count_lines(&paths);
    let workload = match (bench, adapter.as_ref()) {
        (Some((command, runs)), _) => Some((WorkloadSource::BenchCommand, command, runs)),
        (None, Some(adapter_spec)) if workflow.spec().benchmark.requires_workload() => {
            Some((WorkloadSource::Adapter, adapter_spec.clone(), 1))
        }
        _ => None,
    };
    let bench = workload
        .map(|(source, command, runs)| -> Result<JournalBench> {
            let timing = measure_workload_in(&workspace.top, source, &command, runs)?;
            Ok(JournalBench {
                source,
                command,
                runs: timing.total.runs,
                baseline: timing.clone(),
                current: timing,
                host_fingerprint: Some(host_fingerprint()),
            })
        })
        .transpose()?;
    let mut journal = RunJournal {
        working_tree: mode == StartMode::WorkingTree,
        current: base.clone(),
        base,
        paths,
        checks: (checks.into_iter())
            .map(|command| JournalCheck {
                passed: shell_check_passes(&command).0,
                command,
            })
            .collect(),
        bench,
        adapter,
        review_all_modules: review_scope == ModuleReviewScope::AllModules,
        feature_evidence: None,
        model_evidence: None,
        chart_evidence: None,
        pytest_baseline,
        pytest_finish: None,
        was: 0,
        was_lines: lines,
        current_lines: lines,
        rounds: Vec::new(),
        accepted: BTreeMap::new(),
        answered: BTreeMap::new(),
        outside_added: BTreeSet::new(),
        finished: false,
    };
    let (findings, _, evidence) = found(&journal, None)?;
    journal.was = findings.len();
    journal.feature_evidence = evidence.feature;
    journal.model_evidence = evidence.model;
    journal.chart_evidence = evidence.chart;
    Ok(journal)
}

/// Ensures feature-engineering runs remain on the last kept commit before planning or finishing.
pub(super) fn require_locked_feature_head(
    journal: &RunJournal,
    workspace: &RunWorkspace,
) -> Result<()> {
    if journal.feature_evidence.is_some() && journal.working_tree {
        require_current_tree(journal, workspace)?;
    } else if journal.feature_evidence.is_some() {
        workspace.clean()?;
        ensure!(
            workspace.head()? == journal.current,
            "feature review must measure the last kept commit {}",
            journal.current
        );
    }
    Ok(())
}

/// Checks the content of a working-tree run before discarding a fix or using locked evidence.
pub(super) fn require_current_tree(journal: &RunJournal, workspace: &RunWorkspace) -> Result<()> {
    let current = &journal.current;
    let snapshot = snapshot_working_tree(&workspace.top, current, &journal.paths)?;
    ensure!(
        commit_tree_oid(&workspace.top, &snapshot)? == commit_tree_oid(&workspace.top, current)?,
        "restore modified files to match {current} with `git checkout {current} -- <files>` and remove files added by the fix"
    );
    Ok(())
}
