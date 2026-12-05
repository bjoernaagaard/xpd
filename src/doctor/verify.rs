//! Live toolchain verification probes run under isolated `XDG_CONFIG_HOME`, stripped `GIT_*`, and `UV_LOCKED=1`.

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use toml_edit::DocumentMut;
use uuid::Uuid;

use super::planner::{DoctorConflict, DriftSeverity};
use super::spec::{EffectiveSpec, Tool};
use crate::venv::Venv;

/// Whether live external tool probes run offline or online.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeMode {
    Offline,
    Online,
}

/// Online-only probes named in `unverified` when a plain plan runs offline.
const OFFLINE_SKIPPED_PROBES: [&str; 4] = [
    "uv lock check skipped in offline mode",
    "ty check skipped in offline mode",
    "pytest collect skipped in offline mode",
    "uv audit skipped in offline mode",
];

/// Local Ruff probes reported as unverified when no usable Ruff executable exists.
const RUFF_PROBES: [&str; 3] = [
    "ruff settings probe",
    "ruff format probe",
    "ruff host fix probe",
];

/// Ruff formatter stderr phrase naming a lint rule that fights the formatter.
const FORMATTER_CONFLICT_PHRASE: &str = "may cause conflicts when used with the formatter";

/// Disposable stdin filename the formatter probe resolves project settings for.
const FORMATTER_PROBE_FILE: &str = "_xpd_probe.py";

/// Real empty file the host probe asks Ruff to resolve settings for outside any project.
const HOST_PROBE_FILE: &str = "_probe.py";

/// Empty module the post-apply config-only `ty check` targets so source errors stay out of scope.
const TY_EMPTY_FILE: &str = "_xpd_empty.py";

/// ty diagnostic codes that report invalid or stale configuration rather than source problems.
const TY_CONFIG_DIAGNOSTICS: [&str; 7] = [
    "renamed-rule",
    "unknown-rule",
    "project-manager",
    "invalid-glob",
    "invalid-script-metadata",
    "empty-include",
    "unnecessary-overrides-section",
];

/// Test roots `probe_pytest_collect` falls back to when `[tool.pytest].testpaths` is absent.
const DEFAULT_TEST_DIRS: [&str; 2] = ["tests", "e2e"];

/// Directory names never scanned for PEP 723 scripts or sidecar locks.
const SKIPPED_SCAN_DIRS: [&str; 3] = ["__pycache__", "node_modules", "target"];

/// Result of running live toolchain probes against a repository.
#[derive(Debug, Clone, Default, Serialize)]
pub struct LiveProbeReport {
    pub findings: Vec<DoctorConflict>,
    pub unverified: Vec<String>,
}

/// Disposable directory under the system temp dir, unique per process and call, removed on drop.
#[derive(Debug)]
pub(crate) struct ScratchDir(PathBuf);

impl ScratchDir {
    /// Creates `<tmp>/xpd-doctor-<label>-<pid>-<uuid>` so concurrent `xpd` processes never collide.
    ///
    /// # Errors
    ///
    /// Returns an error if the directory cannot be created.
    pub(crate) fn create(label: &str) -> Result<Self> {
        let path = env::temp_dir().join(format!(
            "xpd-doctor-{label}-{}-{}",
            std::process::id(),
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&path).with_context(|| format!("cannot create {}", path.display()))?;
        Ok(Self(path))
    }

    /// Path of the disposable directory.
    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Which files a `ty check` probe type-checks.
#[derive(Debug, Clone, Copy)]
enum TyScope<'a> {
    /// The whole project, as `ty check` discovers it.
    Project,
    /// Only a disposable empty module, so ty reports configuration problems alone.
    ConfigOnly(&'a Path),
}

/// Effective top-level `fix` value Ruff resolved for the host outside any project.
#[derive(Debug, Clone, PartialEq, Eq)]
enum HostFix {
    Enabled { settings_path: Option<PathBuf> },
    Disabled,
}

/// One vulnerability record parsed from `uv audit --output-format json`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AuditVulnerability {
    name: String,
    version: String,
    id: String,
    display_id: Option<String>,
}

/// Runs isolated `ruff`, `ty`, `uv`, and `pytest` verification checks against `root`.
///
/// # Errors
///
/// Returns an error if creating the isolated temporary `XDG_CONFIG_HOME` directory fails.
pub fn run_live_probes(
    root: &Path,
    spec: &EffectiveSpec,
    mode: ProbeMode,
) -> Result<LiveProbeReport> {
    let mut report = LiveProbeReport::default();
    let xdg = ScratchDir::create("xdg")?;

    match locate_tool(Tool::Ruff.name(), root) {
        Ok(ruff) => {
            probe_ruff_settings(&ruff, root, xdg.path(), &mut report);
            probe_ruff_format(&ruff, root, xdg.path(), &mut report);
            probe_ruff_host_fix(&ruff, &mut report);
        }
        Err(reason) => report.unverified.extend(
            RUFF_PROBES
                .iter()
                .map(|probe| format!("{probe} unverified: {reason}")),
        ),
    }
    match mode {
        ProbeMode::Online => {
            probe_uv_lock(root, spec, xdg.path(), &mut report);
            probe_ty_locked(root, xdg.path(), &mut report);
            probe_pytest_collect(root, xdg.path(), &mut report);
            probe_uv_audit(root, spec, xdg.path(), &mut report);
        }
        ProbeMode::Offline => report.unverified.extend(
            OFFLINE_SKIPPED_PROBES
                .iter()
                .map(|probe| (*probe).to_owned()),
        ),
    }
    Ok(report)
}

/// Runs `ty check --project <root> <empty.py>` so only configuration diagnostics can fail.
///
/// Uses `uv run --locked --isolated` when a root `uv.lock` exists, isolated `XDG_CONFIG_HOME`,
/// stripped `GIT_*`, and `UV_LOCKED=1` whenever any lock exists.
///
/// # Errors
///
/// Returns an error if the disposable directory or empty module cannot be created.
pub fn run_ty_config_probe(root: &Path) -> Result<LiveProbeReport> {
    let mut report = LiveProbeReport::default();
    let scratch = ScratchDir::create("ty-config")?;
    let xdg = scratch.path().join("xdg");
    fs::create_dir_all(&xdg).with_context(|| format!("cannot create {}", xdg.display()))?;
    let empty = scratch.path().join(TY_EMPTY_FILE);
    fs::write(&empty, "").with_context(|| format!("cannot write {}", empty.display()))?;
    let locks = lock_inventory(root);
    let mut cmd = match ty_command(root, &xdg, &locks, TyScope::ConfigOnly(&empty)) {
        Ok(cmd) => cmd,
        Err(reason) => {
            report
                .unverified
                .push(format!("ty config probe unverified: {reason}"));
            return Ok(report);
        }
    };
    match cmd.output() {
        Ok(out) => report
            .findings
            .extend(ty_finding("`ty check --project <root> <empty.py>`", &out)),
        Err(err) => report.unverified.push(format!(
            "ty config probe unverified: cannot execute ty: {err}"
        )),
    }
    Ok(report)
}

/// Returns the SHA-256 hex digest of `path`, or `None` if the file does not exist.
pub fn file_sha256(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    Some(format!("{:x}", hasher.finalize()))
}

/// Finds `name` inside the project's virtual environment first, then `PATH`, resolving `mise` shims to real binaries.
pub fn find_executable(name: &str, root: &Path) -> Option<PathBuf> {
    let names = [name.to_owned(), format!("{name}.exe")];
    let venv = Venv::find_from(root).map(|venv| {
        let root = venv.root().to_path_buf();
        vec![root.join("bin"), root.join("Scripts")]
    });
    let path = env::var_os("PATH")
        .map(|path| env::split_paths(&path).collect::<Vec<_>>())
        .unwrap_or_default();
    let candidate = venv
        .into_iter()
        .flatten()
        .chain(path)
        .flat_map(|dir| names.iter().map(move |candidate| dir.join(candidate)))
        .find(|candidate| candidate.is_file())?;
    if candidate.to_string_lossy().contains("mise/shims")
        && let Ok(out) = Command::new("mise")
            .args(["which", name])
            .current_dir(root)
            .output()
        && out.status.success()
    {
        let resolved = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
        if resolved.is_file() {
            return Some(resolved);
        }
    }
    Some(candidate)
}

/// Resolves a usable `name` executable or explains why the probe cannot run.
fn locate_tool(name: &str, root: &Path) -> std::result::Result<PathBuf, String> {
    let path =
        find_executable(name, root).ok_or_else(|| format!("{name} not found on PATH or venv"))?;
    if path.to_string_lossy().contains("mise/shims") {
        return Err(format!(
            "{name} shim has no configured version in this repository"
        ));
    }
    Ok(path)
}

fn strip_git_env(cmd: &mut Command) {
    for (key, _) in env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(&key);
        }
    }
}

fn isolated_command(bin: &Path, root: &Path, xdg_dir: &Path) -> Command {
    let mut cmd = Command::new(bin);
    cmd.current_dir(root);
    strip_git_env(&mut cmd);
    cmd.env("XDG_CONFIG_HOME", xdg_dir);
    cmd.env("UV_LOCKED", "1");
    cmd
}

fn combined_output(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn summary_lines(text: &str, limit: usize) -> String {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(limit)
        .collect::<Vec<_>>()
        .join(" | ")
}

fn blocking(file: &str, message: String) -> DoctorConflict {
    DoctorConflict {
        file: PathBuf::from(file),
        message,
        severity: DriftSeverity::Blocking,
    }
}

fn probe_ruff_settings(ruff: &Path, root: &Path, xdg_dir: &Path, report: &mut LiveProbeReport) {
    let output = isolated_command(ruff, root, xdg_dir)
        .args(["check", "--show-settings", "--no-cache"])
        .output();
    match output {
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            if !out.status.success() {
                report.findings.push(blocking(
                    "pyproject.toml",
                    format!("`ruff check --show-settings` failed: {}", stderr.trim()),
                ));
            } else if stderr.contains("warning:") {
                report.findings.push(blocking(
                    "pyproject.toml",
                    format!(
                        "`ruff check --show-settings` emitted warnings: {}",
                        stderr.trim()
                    ),
                ));
            }
        }
        Err(err) => report.unverified.push(format!(
            "ruff settings probe unverified: cannot execute ruff: {err}"
        )),
    }
}

/// Checks the project's formatter settings on empty stdin so repository source syntax never matters.
fn probe_ruff_format(ruff: &Path, root: &Path, xdg_dir: &Path, report: &mut LiveProbeReport) {
    let output = isolated_command(ruff, root, xdg_dir)
        .args([
            "format",
            "--check",
            "--no-cache",
            "--stdin-filename",
            FORMATTER_PROBE_FILE,
            "-",
        ])
        .stdin(Stdio::null())
        .output();
    match output {
        Ok(out) => report.findings.extend(classify_formatter(&out)),
        Err(err) => report.unverified.push(format!(
            "ruff format probe unverified: cannot execute ruff: {err}"
        )),
    }
}

/// Classifies the stdin formatter probe: conflicts and failures block, other warnings advise.
fn classify_formatter(out: &Output) -> Option<DoctorConflict> {
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stderr = stderr.trim();
    let command = format!("`ruff format --check --stdin-filename {FORMATTER_PROBE_FILE} -`");
    if stderr.contains(FORMATTER_CONFLICT_PHRASE) {
        return Some(blocking(
            "pyproject.toml",
            format!("ruff:format-conflict: {command} reported a formatter conflict: {stderr}"),
        ));
    }
    if !out.status.success() {
        return Some(blocking(
            "pyproject.toml",
            format!(
                "ruff:format-error: {command} exited {}: {stderr}",
                out.status
            ),
        ));
    }
    stderr.contains("warning:").then(|| DoctorConflict {
        file: PathBuf::from("pyproject.toml"),
        message: format!("ruff:format-warning: {command} emitted warnings: {stderr}"),
        severity: DriftSeverity::Advisory,
    })
}

/// Reads the host's effective Ruff `fix` from a disposable non-project directory with incoming XDG and HOME.
fn probe_ruff_host_fix(ruff: &Path, report: &mut LiveProbeReport) {
    let dir = match ScratchDir::create("ruff-host") {
        Ok(dir) => dir,
        Err(err) => {
            report
                .unverified
                .push(format!("ruff host fix probe unverified: {err:#}"));
            return;
        }
    };
    if let Err(err) = fs::write(dir.path().join(HOST_PROBE_FILE), "") {
        report.unverified.push(format!(
            "ruff host fix probe unverified: cannot write {HOST_PROBE_FILE}: {err}"
        ));
        return;
    }
    let mut cmd = Command::new(ruff);
    cmd.current_dir(dir.path())
        .args(["check", "--no-cache", "--show-settings", HOST_PROBE_FILE]);
    strip_git_env(&mut cmd);
    let out = match cmd.output() {
        Ok(out) => out,
        Err(err) => {
            report.unverified.push(format!(
                "ruff host fix probe unverified: cannot execute ruff: {err}"
            ));
            return;
        }
    };
    if !out.status.success() {
        report.unverified.push(format!(
            "ruff host fix probe unverified: `ruff check --show-settings {HOST_PROBE_FILE}` exited {}: {}",
            out.status,
            summary_lines(&String::from_utf8_lossy(&out.stderr), 3)
        ));
        return;
    }
    match parse_host_fix(&String::from_utf8_lossy(&out.stdout)) {
        Some(HostFix::Enabled { settings_path }) => {
            let source = settings_path
                .as_deref()
                .map_or_else(|| "Ruff defaults".to_owned(), |p| p.display().to_string());
            report.findings.push(DoctorConflict {
                file: settings_path.unwrap_or_else(|| PathBuf::from("<host ruff config>")),
                message: format!(
                    "ruff:host-fix: host Ruff config `{source}` sets `fix = true`; ad-hoc `ruff check` outside a configured project rewrites files"
                ),
                severity: DriftSeverity::Advisory,
            });
        }
        Some(HostFix::Disabled) => {}
        None => report.unverified.push(
            "ruff host fix probe unverified: `ruff check --show-settings` printed no top-level `fix`"
                .to_owned(),
        ),
    }
}

/// Parses the top-level `fix = true|false` line and the `Settings path` from `--show-settings`.
fn parse_host_fix(stdout: &str) -> Option<HostFix> {
    let mut settings_path = None;
    let mut fix = None;
    for line in stdout.lines().map(str::trim_end) {
        if let Some(raw) = line.strip_prefix("Settings path: ") {
            let trimmed = raw.trim_matches('"');
            if !trimmed.is_empty() && trimmed != "None" {
                settings_path = Some(PathBuf::from(trimmed));
            }
        } else if line == "fix = true" {
            fix = Some(true);
        } else if line == "fix = false" {
            fix = Some(false);
        }
    }
    fix.map(|enabled| {
        if enabled {
            HostFix::Enabled { settings_path }
        } else {
            HostFix::Disabled
        }
    })
}

fn probe_uv_lock(root: &Path, spec: &EffectiveSpec, xdg_dir: &Path, report: &mut LiveProbeReport) {
    if !root.join("pyproject.toml").is_file() || spec.packaging.tool_only_pyproject {
        return;
    }
    let uv = match locate_tool("uv", root) {
        Ok(uv) => uv,
        Err(reason) => {
            report
                .unverified
                .push(format!("uv lock probe unverified: {reason}"));
            return;
        }
    };
    if !root.join("uv.lock").is_file() {
        report.findings.push(blocking(
            "uv.lock",
            "missing `uv.lock`; run `xpd doctor --apply` or `uv lock`".to_owned(),
        ));
        return;
    }
    match isolated_command(&uv, root, xdg_dir)
        .args(["lock", "--check"])
        .output()
    {
        Ok(out) if !out.status.success() => report.findings.push(blocking(
            "uv.lock",
            format!(
                "`uv lock --check` failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
        )),
        Ok(_) => {}
        Err(err) => report.unverified.push(format!(
            "uv lock probe unverified: cannot execute uv: {err}"
        )),
    }
}

/// Runs project `ty check` and blocks on any failure, config diagnostic, missing sidecar, or lock mutation.
fn probe_ty_locked(root: &Path, xdg_dir: &Path, report: &mut LiveProbeReport) {
    for script in pep723_scripts(root) {
        if !root.join(format!("{script}.lock")).is_file() {
            report.findings.push(blocking(
                &script,
                format!(
                    "ty:missing-script-lock: PEP 723 script `{script}` has no `{script}.lock`; run `uv lock --script {script}`"
                ),
            ));
        }
    }
    let before = lock_inventory(root);
    let output = match ty_command(root, xdg_dir, &before, TyScope::Project) {
        Ok(mut cmd) => cmd.output(),
        Err(reason) => {
            report
                .unverified
                .push(format!("ty check probe unverified: {reason}"));
            return;
        }
    };
    let after = post_ty_lock_inventory(root);
    report.findings.extend(lock_changes(&before, &after));
    match output {
        Ok(out) => report.findings.extend(ty_finding("`ty check`", &out)),
        Err(err) => report.unverified.push(format!(
            "ty check probe unverified: cannot execute ty: {err}"
        )),
    }
}

/// Builds a `ty check` command, via `uv run --locked --isolated` when a root `uv.lock` exists.
fn ty_command(
    root: &Path,
    xdg_dir: &Path,
    locks: &BTreeMap<String, String>,
    scope: TyScope<'_>,
) -> std::result::Result<Command, String> {
    let mut cmd = if root.join("uv.lock").is_file()
        && let Ok(uv) = locate_tool("uv", root)
    {
        let mut cmd = isolated_command(&uv, root, xdg_dir);
        cmd.args(["run", "--locked", "--isolated", "--quiet", "ty"]);
        cmd
    } else {
        isolated_command(&locate_tool(Tool::Ty.name(), root)?, root, xdg_dir)
    };
    cmd.args(["check", "--output-format", "concise"]);
    if let TyScope::ConfigOnly(empty) = scope {
        cmd.arg("--project").arg(root).arg(empty);
    }
    if locks.is_empty() {
        cmd.env_remove("UV_LOCKED");
    }
    Ok(cmd)
}

/// Blocks any unsuccessful ty exit, and any exit-0 configuration diagnostic; source advisories pass.
fn ty_finding(command: &str, out: &Output) -> Option<DoctorConflict> {
    let text = combined_output(out);
    if !out.status.success() {
        return Some(blocking(
            "pyproject.toml",
            format!(
                "ty:check-failed: {command} exited {}: {}",
                out.status,
                summary_lines(&text, 8)
            ),
        ));
    }
    let config: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| is_ty_config_diagnostic(line))
        .collect();
    (!config.is_empty()).then(|| {
        blocking(
            "pyproject.toml",
            format!(
                "ty:config-diagnostic: {command} reported configuration diagnostics: {}",
                config.join(" | ")
            ),
        )
    })
}

/// Whether a concise ty diagnostic line reports configuration rather than source code.
fn is_ty_config_diagnostic(line: &str) -> bool {
    let Some((location, rest)) = line.split_once(": ") else {
        return false;
    };
    let Some((severity, tail)) = rest.split_once('[') else {
        return false;
    };
    if !matches!(severity, "error" | "warning" | "info") {
        return false;
    }
    let Some((code, _)) = tail.split_once(']') else {
        return false;
    };
    let file = location.split(':').next().unwrap_or(location);
    let file_name = Path::new(file).file_name().and_then(|name| name.to_str());
    TY_CONFIG_DIAGNOSTICS.contains(&code) || matches!(file_name, Some("pyproject.toml" | "ty.toml"))
}

/// Relative-path to SHA-256 map of root `uv.lock` and every recursive `*.py.lock` sidecar.
fn lock_inventory(root: &Path) -> BTreeMap<String, String> {
    let mut inventory = BTreeMap::new();
    if let Some(hash) = file_sha256(&root.join("uv.lock")) {
        inventory.insert("uv.lock".to_owned(), hash);
    }
    for rel in scan_files(root, |name| name.ends_with(".py.lock")) {
        if let Some(hash) = file_sha256(&root.join(&rel)) {
            inventory.insert(rel, hash);
        }
    }
    inventory
}

/// Lock inventory taken after the live `ty` child exits; compared against the pre-run inventory.
fn post_ty_lock_inventory(root: &Path) -> BTreeMap<String, String> {
    lock_inventory(root)
}

/// Blocking findings naming every lock whose presence or SHA-256 changed during a probe.
fn lock_changes(
    before: &BTreeMap<String, String>,
    after: &BTreeMap<String, String>,
) -> Vec<DoctorConflict> {
    let paths: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    paths
        .into_iter()
        .filter(|path| before.get(*path) != after.get(*path))
        .map(|path| {
            let digest = |map: &BTreeMap<String, String>| {
                map.get(path)
                    .map_or_else(|| "absent".to_owned(), |hash| format!("sha256:{hash}"))
            };
            blocking(
                path,
                format!(
                    "ty:lock-mutated: `UV_LOCKED=1 ty check` changed `{path}` ({} -> {})",
                    digest(before),
                    digest(after)
                ),
            )
        })
        .collect()
}

/// Repository-relative `.py` files whose text holds a PEP 723 `# /// script` metadata block.
fn pep723_scripts(root: &Path) -> Vec<String> {
    scan_files(root, |name| {
        Path::new(name).extension().and_then(|ext| ext.to_str()) == Some("py")
    })
    .into_iter()
    .filter(|rel| {
        fs::read_to_string(root.join(rel)).is_ok_and(|text| has_pep723_script_block(&text))
    })
    .collect()
}

/// Matches a real PEP 723 `# /// script` ... `# ///` block made solely of column-0 Python comments.
///
/// Checking tree-sitter `comment` tokens prevents look-alike text inside string literals from being
/// treated as an executable PEP 723 script.
pub(crate) fn has_pep723_script_block(text: &str) -> bool {
    if !text.contains("# /// script") {
        return false;
    }
    let tree = crate::syntax::parse(text);
    let line_comments: BTreeSet<usize> = tree
        .root()
        .dfs()
        .filter(|node| node.kind() == "comment")
        .filter_map(|node| {
            let (line, col) = node.start_pos().byte_point();
            (col == 0).then_some(line)
        })
        .collect();
    let lines: Vec<&str> = text.lines().collect();
    let mut idx = 0;
    while idx < lines.len() {
        if lines[idx].trim_end() != "# /// script" || !line_comments.contains(&idx) {
            idx += 1;
            continue;
        }
        idx += 1;
        while idx < lines.len() && line_comments.contains(&idx) {
            let line = lines[idx].trim_end();
            if line == "# ///" {
                return true;
            }
            if !(line == "#" || line.starts_with("# ")) {
                break;
            }
            idx += 1;
        }
        idx += 1;
    }
    false
}

/// Repository-relative files accepted by `keep`, skipping hidden, cache, and vendored directories.
fn scan_files(root: &Path, keep: impl Fn(&str) -> bool) -> Vec<String> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if !name.starts_with('.') && !SKIPPED_SCAN_DIRS.contains(&name.as_str()) {
                    pending.push(path);
                }
            } else if kind.is_file()
                && keep(&name)
                && let Ok(rel) = path.strip_prefix(root)
            {
                found.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    found.sort();
    found
}

fn read_pyproject(root: &Path) -> Option<DocumentMut> {
    fs::read_to_string(root.join("pyproject.toml"))
        .ok()?
        .parse()
        .ok()
}

/// Whether any `[tool.pytest].testpaths` entry exists, falling back to `tests` or `e2e`.
fn has_any_test_dir(root: &Path, pyproject: Option<&DocumentMut>) -> bool {
    match pyproject.and_then(declared_testpaths) {
        Some(paths) => paths.iter().any(|path| root.join(path).exists()),
        None => DEFAULT_TEST_DIRS.iter().any(|dir| root.join(dir).is_dir()),
    }
}

/// String entries of `[tool.pytest].testpaths`, or `None` when the key is absent.
fn declared_testpaths(doc: &DocumentMut) -> Option<Vec<String>> {
    let array = doc
        .get("tool")?
        .get("pytest")?
        .get("testpaths")?
        .as_array()?;
    Some(
        array
            .iter()
            .filter_map(|value| value.as_str().map(str::to_owned))
            .collect(),
    )
}

/// Collects tests in a disposable `uv run --locked --isolated` environment, never the project `.venv`.
fn probe_pytest_collect(root: &Path, xdg_dir: &Path, report: &mut LiveProbeReport) {
    let pyproject = read_pyproject(root);
    if !has_any_test_dir(root, pyproject.as_ref()) || !root.join("uv.lock").is_file() {
        return;
    }
    let Ok(uv) = locate_tool("uv", root) else {
        return;
    };
    let mut args = vec!["run", "--locked", "--isolated"];
    if pyproject
        .as_ref()
        .is_some_and(|doc| doc.contains_key("build-system"))
    {
        args.push("--no-editable");
    }
    args.extend(["--quiet", "pytest", "--collect-only", "-q"]);
    let output = isolated_command(&uv, root, xdg_dir).args(&args).output();
    match output {
        Ok(out) if !out.status.success() && out.status.code() != Some(5) => {
            report.findings.push(blocking(
                "pyproject.toml",
                format!(
                    "`uv {}` failed: {}",
                    args.join(" "),
                    summary_lines(&combined_output(&out), 6)
                ),
            ));
        }
        Ok(_) => {}
        Err(err) => report.unverified.push(format!(
            "pytest collect probe unverified: cannot execute uv: {err}"
        )),
    }
}

/// Audits the locked dependency set online; transport or malformed output stays unverified.
fn probe_uv_audit(root: &Path, spec: &EffectiveSpec, xdg_dir: &Path, report: &mut LiveProbeReport) {
    if spec.packaging.tool_only_pyproject || !root.join("uv.lock").is_file() {
        return;
    }
    let uv = match locate_tool("uv", root) {
        Ok(uv) => uv,
        Err(reason) => {
            report
                .unverified
                .push(format!("uv audit probe unverified: {reason}"));
            return;
        }
    };
    let out = match isolated_command(&uv, root, xdg_dir)
        .args(["audit", "--locked", "--output-format", "json"])
        .output()
    {
        Ok(out) => out,
        Err(err) => {
            report.unverified.push(format!(
                "uv audit probe unverified: cannot execute uv: {err}"
            ));
            return;
        }
    };
    let stderr = summary_lines(&String::from_utf8_lossy(&out.stderr), 3);
    match parse_audit_report(&out.stdout) {
        Some(vulns) if vulns.is_empty() && !out.status.success() => report.unverified.push(format!(
            "uv audit probe unverified: `uv audit --locked` exited {} without vulnerability records: {stderr}",
            out.status
        )),
        Some(vulns) => report
            .findings
            .extend(vulns.into_iter().map(audit_finding)),
        None => report.unverified.push(format!(
            "uv audit probe unverified: `uv audit --locked --output-format json` exited {} without a readable report: {stderr}",
            out.status
        )),
    }
}

fn audit_finding(vuln: AuditVulnerability) -> DoctorConflict {
    let alias = vuln
        .display_id
        .filter(|display| *display != vuln.id)
        .map(|display| format!(" ({display})"))
        .unwrap_or_default();
    blocking(
        "uv.lock",
        format!(
            "uv:audit-vulnerability: {} {} is affected by {}{alias}",
            vuln.name, vuln.version, vuln.id
        ),
    )
}

/// Parses `uv audit --output-format json`; `None` when the report is missing or malformed.
fn parse_audit_report(stdout: &[u8]) -> Option<Vec<AuditVulnerability>> {
    let json: Value = serde_json::from_slice(stdout).ok()?;
    json.get("vulnerabilities")?
        .as_array()?
        .iter()
        .map(|vuln| {
            let dependency = vuln.get("dependency")?;
            Some(AuditVulnerability {
                name: dependency.get("name")?.as_str()?.to_owned(),
                version: dependency.get("version")?.as_str()?.to_owned(),
                id: vuln.get("id")?.as_str()?.to_owned(),
                display_id: vuln
                    .get("display_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            })
        })
        .collect()
}
