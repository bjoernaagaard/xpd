//! Live toolchain verification probes run under isolated `XDG_CONFIG_HOME`, stripped `GIT_*`, and `UV_LOCKED=1`.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::planner::{DoctorConflict, DriftSeverity};
use super::spec::Tool;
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

/// Result of running live toolchain probes against a repository.
#[derive(Debug, Clone, Default, Serialize)]
pub struct LiveProbeReport {
    pub findings: Vec<DoctorConflict>,
    pub unverified: Vec<String>,
}

/// Runs isolated `ruff`, `ty`, `uv`, and `pytest` verification checks against `root`.
///
/// # Errors
///
/// Returns an error if creating the isolated temporary `XDG_CONFIG_HOME` directory fails.
pub fn run_live_probes(root: &Path, mode: ProbeMode) -> Result<LiveProbeReport> {
    let mut report = LiveProbeReport::default();
    let xdg_dir = env::temp_dir().join(format!("xpd-doctor-xdg-{}", std::process::id()));
    fs::create_dir_all(&xdg_dir).with_context(|| format!("cannot create {}", xdg_dir.display()))?;

    probe_ruff_settings(root, &xdg_dir, &mut report);
    match mode {
        ProbeMode::Online => {
            probe_uv_lock(root, &xdg_dir, &mut report);
            probe_ty_locked(root, &xdg_dir, &mut report);
            probe_pytest_collect(root, &xdg_dir, &mut report);
        }
        ProbeMode::Offline => report.unverified.extend(
            OFFLINE_SKIPPED_PROBES
                .iter()
                .map(|probe| (*probe).to_owned()),
        ),
    }

    let _ = fs::remove_dir_all(&xdg_dir);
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

fn isolated_command(bin: &Path, root: &Path, xdg_dir: &Path) -> Command {
    let mut cmd = Command::new(bin);
    cmd.current_dir(root);
    for (key, _) in env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(&key);
        }
    }
    cmd.env("XDG_CONFIG_HOME", xdg_dir);
    cmd.env("UV_LOCKED", "1");
    cmd
}

fn probe_ruff_settings(root: &Path, xdg_dir: &Path, report: &mut LiveProbeReport) {
    let Some(ruff) = find_executable(Tool::Ruff.name(), root) else {
        report
            .unverified
            .push("ruff not found on PATH or venv".to_owned());
        return;
    };
    if ruff.to_string_lossy().contains("mise/shims") {
        report
            .unverified
            .push("ruff shim has no configured version in this repository".to_owned());
        return;
    }
    let output = isolated_command(&ruff, root, xdg_dir)
        .args(["check", "--show-settings", "--no-cache"])
        .output();
    match output {
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            if !out.status.success() {
                report.findings.push(DoctorConflict {
                    file: PathBuf::from("pyproject.toml"),
                    message: format!("`ruff check --show-settings` failed: {}", stderr.trim()),
                    severity: DriftSeverity::Blocking,
                });
            } else if stderr.contains("warning:") {
                report.findings.push(DoctorConflict {
                    file: PathBuf::from("pyproject.toml"),
                    message: format!(
                        "`ruff check --show-settings` emitted warnings: {}",
                        stderr.trim()
                    ),
                    severity: DriftSeverity::Blocking,
                });
            }
        }
        Err(err) => {
            report
                .unverified
                .push(format!("cannot execute ruff: {err}"));
        }
    }
}

fn probe_uv_lock(root: &Path, xdg_dir: &Path, report: &mut LiveProbeReport) {
    if !root.join("pyproject.toml").is_file() {
        return;
    }
    let Some(uv) = find_executable("uv", root) else {
        report
            .unverified
            .push("uv not found on PATH or venv".to_owned());
        return;
    };
    if !root.join("uv.lock").is_file() {
        report.findings.push(DoctorConflict {
            file: PathBuf::from("uv.lock"),
            message: "missing `uv.lock`; run `xpd doctor --apply` or `uv lock`".to_owned(),
            severity: DriftSeverity::Blocking,
        });
        return;
    }
    let output = isolated_command(&uv, root, xdg_dir)
        .args(["lock", "--check"])
        .output();
    if let Ok(out) = output
        && !out.status.success()
    {
        let stderr = String::from_utf8_lossy(&out.stderr);
        report.findings.push(DoctorConflict {
            file: PathBuf::from("uv.lock"),
            message: format!("`uv lock --check` failed: {}", stderr.trim()),
            severity: DriftSeverity::Blocking,
        });
    }
}

fn probe_ty_locked(root: &Path, xdg_dir: &Path, report: &mut LiveProbeReport) {
    let lock_path = root.join("uv.lock");
    let before_hash = file_sha256(&lock_path);
    let output = if lock_path.is_file()
        && let Some(uv) = find_executable("uv", root)
    {
        isolated_command(&uv, root, xdg_dir)
            .args(["run", "--locked", "--isolated", "ty", "check"])
            .output()
    } else {
        let Some(ty) = find_executable(Tool::Ty.name(), root) else {
            report
                .unverified
                .push("ty not found on PATH or venv".to_owned());
            return;
        };
        if ty.to_string_lossy().contains("mise/shims") {
            report
                .unverified
                .push("ty shim has no configured version in this repository".to_owned());
            return;
        }
        isolated_command(&ty, root, xdg_dir).arg("check").output()
    };
    let after_hash = file_sha256(&lock_path);
    if before_hash.is_some() && before_hash != after_hash {
        report.findings.push(DoctorConflict {
            file: PathBuf::from("uv.lock"),
            message: "`UV_LOCKED=1 ty check` mutated `uv.lock` unexpectedly".to_owned(),
            severity: DriftSeverity::Blocking,
        });
    }
    if let Ok(out) = output
        && !out.status.success()
    {
        let msg = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        if msg.contains("invalid") || msg.contains("unknown") || msg.contains("error[") {
            let first = msg.lines().next().unwrap_or("ty check failed");
            report.findings.push(DoctorConflict {
                file: PathBuf::from("pyproject.toml"),
                message: format!("`UV_LOCKED=1 ty check` reported diagnostics: {first}"),
                severity: DriftSeverity::Blocking,
            });
        }
    }
}

fn probe_pytest_collect(root: &Path, xdg_dir: &Path, report: &mut LiveProbeReport) {
    if !root.join("tests").is_dir() && !root.join("e2e").is_dir() {
        return;
    }
    let Some(uv) = find_executable("uv", root) else {
        return;
    };
    if !root.join("uv.lock").is_file() {
        return;
    }
    let output = isolated_command(&uv, root, xdg_dir)
        .args(["run", "--locked", "pytest", "--collect-only", "-q"])
        .output();
    if let Ok(out) = output
        && !out.status.success()
        && out.status.code() != Some(5)
    {
        let msg = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let summary = msg.lines().take(3).collect::<Vec<_>>().join(" | ");
        report.findings.push(DoctorConflict {
            file: PathBuf::from("pyproject.toml"),
            message: format!("`uv run --locked pytest --collect-only` failed: {summary}"),
            severity: DriftSeverity::Blocking,
        });
    }
}
