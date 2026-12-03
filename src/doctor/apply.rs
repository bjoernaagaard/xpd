//! `xpd doctor --apply`: writes the plan to `pyproject.toml`, refreshes the lock files the
//! project's kind needs, and records the profile revision last.
//!
//! The write runs under a journal, the folder `.xpd-apply` at the project root. Making the
//! folder is the writer lock, and it holds the prior content of every file the write touches.
//! A failed lock refresh or a check that finds drift after the write puts the prior content back.
//! A journal that a dead process left behind is restored by the next apply before it plans.
//! Apply never syncs an environment, installs hooks, runs project scripts or publishes.

use crate::journal::{Journal, read, replace};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;

use super::catalog::Catalog;
use super::plan::{self, Change, Lock, PYPROJECT, Plan, Request};
use super::profile::Profile;

/// What one apply did.
#[derive(Debug, Serialize)]
pub(crate) struct Applied {
    pub(crate) revision: i64,
    pub(crate) kind: Option<String>,
    /// The tools whose settings the project holds. `None` when it holds the whole profile.
    pub(crate) tools: Option<Vec<&'static str>>,
    pub(crate) changes: Vec<Change>,
    pub(crate) locks: Vec<Lock>,
    /// Files restored from the journal of an apply that did not finish.
    pub(crate) recovered: Vec<PathBuf>,
}

impl Applied {
    pub(crate) fn to_text(&self) -> String {
        let mut out = String::new();
        for file in &self.recovered {
            let _ = writeln!(
                out,
                "Restored {} from an apply that did not finish.",
                file.display()
            );
        }
        if self.changes.is_empty() && self.locks.is_empty() {
            let _ = writeln!(
                out,
                "The project matches profile revision {}. Nothing to apply.",
                self.revision
            );
            return out;
        }
        if !self.changes.is_empty() {
            let _ = writeln!(
                out,
                "Applied profile revision {}, kind {}{}, to {PYPROJECT}.",
                self.revision,
                self.kind.as_deref().unwrap_or_default(),
                self.tools
                    .as_ref()
                    .map_or_else(String::new, |tools| format!(", tools {}", tools.join(", ")))
            );
        }
        for change in &self.changes {
            let _ = writeln!(
                out,
                "  {} {}: {} -> {}",
                change.path, change.item, change.old, change.new
            );
        }
        for lock in &self.locks {
            let _ = writeln!(
                out,
                "Ran {}, which wrote {}.",
                lock.command.join(" "),
                lock.file.display()
            );
        }
        out
    }
}

/// Applies the profile to the project at `root`.
///
/// # Errors
///
/// Returns an error, after putting back the prior content of every file, if the plan has a
/// conflict or an exception the profile does not accept, the kind is not named, another apply
/// runs, a file changed while planning, a lock refresh fails, or drift remains after the write.
pub(crate) fn run(
    root: &Path,
    catalog: &Catalog,
    profile: &Profile,
    files: &[PathBuf],
    kind: Option<&str>,
    tools: &[String],
) -> Result<Applied> {
    let recovered = Journal::recover(root)?;
    let request = |stamp| Request { kind, tools, stamp };
    let mut full = plan::compute(root, catalog, profile, files, request(true))?;
    full.check_tools(root, super::validate::Fetch::Online);
    if !full.unverified.is_empty() {
        bail!(
            "doctor wrote nothing, because it could not check the settings it would write:\n  {}",
            full.unverified.join("\n  ")
        );
    }
    if full.kind_from == Some("suggestion") {
        bail!(
            "missing profile kind: {PYPROJECT} records no kind. Name it: xpd doctor --apply --kind {}, which doctor suggests because {}",
            full.kind.as_deref().unwrap_or_default(),
            full.kind_evidence.as_deref().unwrap_or_default()
        );
    }
    let blockers = full.blockers();
    if !blockers.is_empty() {
        bail!(
            "doctor wrote nothing, because the plan has conflicts:\n  {}",
            blockers.join("\n  ")
        );
    }
    full.check_locks(root)?;
    if !full.drifts() {
        return Ok(Applied {
            revision: full.revision,
            kind: full.kind,
            tools: full.tools,
            changes: Vec::new(),
            locks: Vec::new(),
            recovered,
        });
    }
    let settings = plan::compute(root, catalog, profile, files, request(false))?;
    let locks: Vec<Lock> = full
        .locks
        .iter()
        .filter(|lock| lock.state != "present")
        .cloned()
        .collect();
    if !locks.is_empty() {
        uv_runs()?;
    }
    let mut touched = vec![PathBuf::from(PYPROJECT)];
    touched.extend(settings.owned.iter().map(|owned| owned.path.clone()));
    touched.extend(locks.iter().map(|lock| lock.file.clone()));
    Journal::transaction(root, &touched, || {
        write(
            root, catalog, profile, files, request, &full, &settings, &locks,
        )
    })?;
    Ok(Applied {
        revision: full.revision,
        kind: full.kind,
        tools: full.tools,
        changes: full.changes,
        locks,
        recovered,
    })
}

/// The writes of one apply, inside its journal.
#[expect(
    clippy::too_many_arguments,
    reason = "the write needs both plans and what made them"
)]
fn write<'a>(
    root: &Path,
    catalog: &Catalog,
    profile: &Profile,
    files: &[PathBuf],
    request: impl Fn(bool) -> Request<'a>,
    full: &Plan,
    settings: &Plan,
    locks: &[Lock],
) -> Result<()> {
    let file = root.join(PYPROJECT);
    let now = read(&file)?;
    ensure!(
        now == full.before,
        "{PYPROJECT} changed while doctor planned. Run xpd doctor --apply again"
    );
    for owned in &settings.owned {
        let path = root.join(&owned.path);
        ensure!(
            read(&path)? == owned.before,
            "{} changed while doctor planned. Run xpd doctor --apply again",
            owned.path.display()
        );
    }
    if Some(&settings.after) != full.before.as_ref() {
        replace(&file, &settings.after)?;
    }
    for owned in &settings.owned {
        let path = root.join(&owned.path);
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)
                .with_context(|| format!("cannot make {}", folder.display()))?;
        }
        replace(&path, &owned.after)?;
    }
    for lock in locks {
        refresh(root, &lock.command)?;
    }
    let mut check = plan::compute(root, catalog, profile, files, request(false))?;
    check.check_locks(root)?;
    let left = check.drift();
    ensure!(
        left.is_empty(),
        "drift remains after the write:\n  {}",
        left.join("\n  ")
    );
    let stamped = plan::compute(root, catalog, profile, files, request(true))?;
    if Some(&stamped.after) != stamped.before.as_ref() {
        replace(&file, &stamped.after)?;
    }
    if stamped.scope.whole() {
        format_toml(root, "1.11.3")?;
    }
    Ok(())
}

/// Runs `command`, which writes a lock file. When uv cannot lock because an index gives no upload
/// time for a package, the error names every such package, so one edit lets the next apply pass.
fn refresh(root: &Path, command: &[String]) -> Result<()> {
    let output = lock_run(root, command, &[])?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let shown = command.join(" ");
    let cause = crate::output::hosts_only(stderr.trim());
    let undated = undated(root, command, &stderr)?;
    let Some(first) = undated.first() else {
        bail!("doctor command failed: {shown} failed: {cause}");
    };
    bail!(
        "doctor command failed: {shown} failed, because an index gives no upload time for {}, so uv cannot tell whether an upload is older than exclude-newer. Name each of them in exclude-newer-package of [tool.uv], as in {first} = false, and run xpd doctor --apply again. uv said: {cause}",
        undated.join(", ")
    );
}

/// Runs the lock command `command` with `extra` arguments.
fn lock_run(root: &Path, command: &[String], extra: &[String]) -> Result<std::process::Output> {
    let (program, args) = command.split_first().context("a lock has a command")?;
    Command::new(program)
        .args(args)
        .args(extra)
        .current_dir(root)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("cannot run {}", command.join(" ")))
}

/// The packages that keep `command` from locking because their index gives no upload time. uv
/// stops at the first one, so this runs the command again with the ones found so far exempt,
/// until uv names no new one.
fn undated(root: &Path, command: &[String], stderr: &str) -> Result<Vec<String>> {
    let mut found = missing_upload_dates(stderr);
    let mut known = 0;
    while found.len() > known {
        known = found.len();
        let exempt: Vec<String> = found
            .iter()
            .flat_map(|name| {
                [
                    "--exclude-newer-package".to_owned(),
                    format!("{name}=false"),
                ]
            })
            .collect();
        let output = lock_run(root, command, &exempt)?;
        if output.status.success() {
            break;
        }
        for name in missing_upload_dates(&String::from_utf8_lossy(&output.stderr)) {
            if !found.contains(&name) {
                found.push(name);
            }
        }
    }
    Ok(found)
}

/// The packages that uv's messages in `stderr` name as missing an upload date, each once, by
/// the name at the start of the file uv names, such as `pkg` of `pkg-1.0.0-py3-none-any.whl`.
fn missing_upload_dates(stderr: &str) -> Vec<String> {
    let mut names = Vec::new();
    for line in stderr.lines() {
        let Some((before, _)) = line.split_once("` is missing an upload date") else {
            continue;
        };
        let Some((_, file)) = before.rsplit_once('`') else {
            continue;
        };
        let wheel = Path::new(file)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("whl"));
        let stem = if wheel {
            file.split('-').next()
        } else {
            file.rsplit_once('-').map(|(name, _)| name)
        };
        let Some(name) = stem.map(|name| name.replace('_', "-").to_lowercase()) else {
            continue;
        };
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// Formats `pyproject.toml` with Tombi at `release`, the profile's TOML formatter, so the file
/// that apply wrote passes `tombi format --check`. It runs `uv tool run`, which takes Tombi from
/// uv's cache first, so it needs no synced environment.
fn format_toml(root: &Path, release: &str) -> Result<()> {
    let from = format!("tombi=={release}");
    let output = Command::new("uv")
        .args([
            "--quiet", "tool", "run", "--from", &from, "tombi", "format", PYPROJECT,
        ])
        .current_dir(root)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("cannot run uv tool run --from {from} tombi format"))?;
    ensure!(
        output.status.success(),
        "tombi format {PYPROJECT} failed: {}",
        crate::output::hosts_only(String::from_utf8_lossy(&output.stderr).trim())
    );
    Ok(())
}

/// Checks that `uv` runs, before any file changes.
fn uv_runs() -> Result<()> {
    let output = Command::new("uv")
        .arg("--version")
        .stdin(Stdio::null())
        .output();
    match output {
        Ok(output) if output.status.success() => Ok(()),
        Ok(output) => bail!(
            "uv --version failed, so doctor cannot write the lock files: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ),
        Err(error) => bail!("doctor needs uv on PATH to write the lock files: {error}"),
    }
}
