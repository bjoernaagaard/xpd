//! Tokio-free analyzer and non-destructive `toml_edit` planner for `xpd doctor`.

mod packaging;
mod pytest;
mod ruff;
mod ty;

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use toml_edit::{Array, DocumentMut, Item, Table, Value};

use super::config::{
    DoctorConfig, LoadedConfig, Overlay, Waiver, doctor_table_has_stale_version_keys, ensure_table,
    nested_table, read_doctor_config, strip_stale_version_keys, unknown_doctor_keys,
    validate_overlays, write_doctor_config,
};
use super::overlays::{compose, detect_overlays, is_auto_detected};
use super::spec::EffectiveSpec;

/// Policy tier separating fail-closed invariants from composable overlays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PolicyTier {
    StrictCore,
    ComposableOverlay,
}

/// Severity of one detected configuration or policy finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DriftSeverity {
    Blocking,
    Advisory,
    Waived,
}

/// One planned change or finding comparing a project against its [`EffectiveSpec`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DoctorChange {
    pub id: String,
    pub tool: &'static str,
    pub tier: PolicyTier,
    pub severity: DriftSeverity,
    pub path: String,
    pub old: String,
    pub new: String,
    pub reason: String,
}

/// A structural conflict that blocks convergence until resolved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DoctorConflict {
    pub file: PathBuf,
    pub message: String,
    pub severity: DriftSeverity,
}

/// One managed file written alongside `pyproject.toml` during apply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ManagedFile {
    pub path: PathBuf,
    pub before: Option<String>,
    pub after: String,
    pub reason: String,
}

/// Live probe results that could not verify the project, kept apart from blocking findings.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ProbeSummary {
    /// Named probes that were skipped or could not run, such as offline-mode skips.
    pub unverified: Vec<String>,
}

/// Complete read-only plan produced without booting Tokio or touching disk.
#[derive(Debug, Clone, Serialize)]
pub struct DoctorPlan {
    pub root: PathBuf,
    pub overlays: BTreeSet<Overlay>,
    pub waivers: Vec<Waiver>,
    pub changes: Vec<DoctorChange>,
    pub conflicts: Vec<DoctorConflict>,
    pub managed_files: Vec<ManagedFile>,
    pub bench_hints: Vec<String>,
    pub advice_notes: Vec<String>,
    pub probes: ProbeSummary,
    pub diff: String,
    #[serde(skip_serializing)]
    pub pyproject_before: Option<String>,
    #[serde(skip_serializing)]
    pub pyproject_after: String,
    #[serde(skip_serializing)]
    pub spec: EffectiveSpec,
}

impl DoctorPlan {
    /// Whether any blocking drift or conflict remains unwaived.
    pub fn has_blocking_drift(&self) -> bool {
        self.changes
            .iter()
            .any(|c| c.severity == DriftSeverity::Blocking)
            || self
                .conflicts
                .iter()
                .any(|c| c.severity == DriftSeverity::Blocking)
    }

    /// Whether any file edit would be written on apply.
    pub fn has_edits(&self) -> bool {
        self.pyproject_before.as_deref() != Some(self.pyproject_after.as_str())
            || self
                .managed_files
                .iter()
                .any(|f| f.before.as_deref() != Some(f.after.as_str()))
    }
}

/// Input parameters for computing a [`DoctorPlan`].
#[derive(Debug, Clone, Default)]
pub struct PlanRequest {
    /// Additional overlays requested on the CLI.
    pub extra_overlays: Vec<Overlay>,
    /// Optional waiver appended during a `waive` operation.
    pub add_waiver: Option<Waiver>,
}

/// Whether a repository currently uses pytest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PytestUsage {
    Active,
    Absent,
}

/// Target boolean value for a TOML setting without passing raw `bool` parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BoolTarget {
    True,
    False,
}

impl BoolTarget {
    const fn as_bool(self) -> bool {
        matches!(self, Self::True)
    }
}

macro_rules! bool_target {
    ($flag:expr) => {
        if $flag {
            BoolTarget::True
        } else {
            BoolTarget::False
        }
    };
}
pub(super) use bool_target;

/// Computes a complete, Tokio-free [`DoctorPlan`] for the repository at `root`.
///
/// # Errors
///
/// Returns an error if `pyproject.toml` is invalid TOML, `[tool.xpd.doctor]` has invalid overlays/waivers, or conflicting overlays are requested.
pub fn compute_plan(root: &Path, request: &PlanRequest) -> Result<DoctorPlan> {
    let pyproject_path = root.join("pyproject.toml");
    let pyproject_before = if pyproject_path.is_file() {
        Some(
            fs::read_to_string(&pyproject_path)
                .with_context(|| format!("cannot read {}", pyproject_path.display()))?,
        )
    } else {
        None
    };
    let source = pyproject_before.as_deref().unwrap_or("");

    let mut config = resolve_config(root, &parse_pyproject(source)?, request)?;
    if let Some(waiver) = &request.add_waiver {
        waiver.validate()?;
        if !config
            .waivers
            .iter()
            .any(|w| w.id == waiver.id && w.files == waiver.files)
        {
            config.waivers.push(waiver.clone());
        }
    }

    let mut pass = plan_pass(root, source, &config, request)?;
    let mut passes = 1;
    loop {
        let settled = resolve_config(root, &pass.doc, request)?.overlays;
        if settled == config.overlays {
            break;
        }
        ensure!(
            passes < MAX_OVERLAY_PASSES,
            "xpd:overlay-fixed-point: overlays did not converge after {MAX_OVERLAY_PASSES} planning passes ({:?} -> {:?})",
            config.overlays,
            settled
        );
        config.overlays = settled;
        pass = plan_pass(root, source, &config, request)?;
        passes += 1;
    }

    let pyproject_after = pass.doc.to_string();
    let diff = unified_diff("pyproject.toml", source, &pyproject_after);

    Ok(DoctorPlan {
        root: root.to_path_buf(),
        overlays: config.overlays,
        waivers: config.waivers,
        changes: pass.changes,
        conflicts: pass.conflicts,
        managed_files: pass.managed_files,
        bench_hints: pass.spec.bench_hints.clone(),
        advice_notes: pass.spec.advice_notes.clone(),
        probes: ProbeSummary::default(),
        diff,
        pyproject_before,
        pyproject_after,
        spec: pass.spec,
    })
}

/// Upper bound on planning passes while doctor-supplied inputs (such as `requires-python`) settle live overlays.
const MAX_OVERLAY_PASSES: usize = 4;

/// One planning pass over the original `pyproject.toml` for a fixed overlay set.
struct PlanPass {
    doc: DocumentMut,
    spec: EffectiveSpec,
    changes: Vec<DoctorChange>,
    conflicts: Vec<DoctorConflict>,
    managed_files: Vec<ManagedFile>,
}

fn parse_pyproject(source: &str) -> Result<DocumentMut> {
    source.parse().context("cannot parse pyproject.toml")
}

fn plan_pass(
    root: &Path,
    source: &str,
    config: &DoctorConfig,
    request: &PlanRequest,
) -> Result<PlanPass> {
    let mut doc = parse_pyproject(source)?;
    let spec = compose(&config.overlays)?;
    let mut changes = Vec::new();
    let mut conflicts = Vec::new();
    let mut managed_files = Vec::new();
    reject_legacy_profile(&doc, &mut conflicts);
    reject_legacy_pytest_ini_options(&doc, &mut conflicts);
    reject_unknown_doctor_keys(&doc, &mut conflicts);

    let waiver_ids = unscoped_waiver_ids(&config.waivers);
    let uses_pytest = if project_uses_pytest(root, &doc) {
        PytestUsage::Active
    } else {
        PytestUsage::Absent
    };

    packaging::plan_packaging(
        root,
        &mut doc,
        &spec,
        &waiver_ids,
        &mut changes,
        &mut conflicts,
        &mut managed_files,
    )?;
    ruff::plan_ruff(
        root,
        &mut doc,
        &spec,
        &waiver_ids,
        &mut changes,
        &mut conflicts,
    )?;
    ty::plan_ty(
        root,
        &mut doc,
        &spec,
        &config.waivers,
        &mut changes,
        &mut conflicts,
    )?;
    pytest::plan_pytest(
        root,
        &mut doc,
        &spec,
        uses_pytest,
        &config.waivers,
        &mut changes,
        &mut conflicts,
        &mut managed_files,
    )?;
    ty::scan_python_sources(root, &config.waivers, &mut conflicts)?;

    let persisted = persisted_config(&doc, config, request)?;
    stamp_doctor_table(&mut doc, &persisted, &mut changes)?;

    Ok(PlanPass {
        doc,
        spec,
        changes,
        conflicts,
        managed_files,
    })
}

/// Pushes a blocking `xpd:legacy-profile` conflict when `[tool.xpd.profile]` exists, leaving the table untouched.
fn reject_legacy_profile(doc: &DocumentMut, conflicts: &mut Vec<DoctorConflict>) {
    if nested_table(doc.as_table(), &["tool", "xpd", "profile"]).is_some() {
        conflicts.push(DoctorConflict {
            file: PathBuf::from("pyproject.toml"),
            message: "xpd:legacy-profile: [tool.xpd.profile] is no longer read; move its settings to [tool.xpd.doctor] by hand and delete the table".to_owned(),
            severity: DriftSeverity::Blocking,
        });
    }
}

/// Pushes a blocking `pytest:legacy-ini-options` conflict when `[tool.pytest.ini_options]` exists, leaving the table untouched.
fn reject_legacy_pytest_ini_options(doc: &DocumentMut, conflicts: &mut Vec<DoctorConflict>) {
    if nested_table(doc.as_table(), &["tool", "pytest", "ini_options"]).is_some() {
        conflicts.push(DoctorConflict {
            file: PathBuf::from("pyproject.toml"),
            message: "pytest:legacy-ini-options: [tool.pytest.ini_options] is no longer migrated; move settings to native [tool.pytest] and delete [tool.pytest.ini_options]".to_owned(),
            severity: DriftSeverity::Blocking,
        });
    }
}

/// Pushes a blocking `xpd:unknown-doctor-key` conflict for every key `[tool.xpd.doctor]` does not define.
fn reject_unknown_doctor_keys(doc: &DocumentMut, conflicts: &mut Vec<DoctorConflict>) {
    for key in unknown_doctor_keys(doc) {
        conflicts.push(DoctorConflict {
            file: PathBuf::from("pyproject.toml"),
            message: format!(
                "xpd:unknown-doctor-key: [tool.xpd.doctor].{key} is not a doctor setting; remove it by hand"
            ),
            severity: DriftSeverity::Blocking,
        });
    }
}

/// Overlays to record in `[tool.xpd.doctor]` without churning a stored table.
///
/// A stored table keeps its still-effective entries plus explicit CLI `--overlay` flags; live markers and
/// `py314` stay recomputed each run instead of being written, so stale stored `py314` drops and comments
/// survive. A fresh table records every effective overlay except auto-detected ones (or ones named on the CLI).
fn persisted_config(
    doc: &DocumentMut,
    config: &DoctorConfig,
    request: &PlanRequest,
) -> Result<DoctorConfig> {
    let (stored, origin) = match read_doctor_config(doc)? {
        LoadedConfig::Current(cfg) => (cfg.overlays, ConfigOrigin::Stored),
        LoadedConfig::Absent => (BTreeSet::new(), ConfigOrigin::Fresh),
    };
    Ok(DoctorConfig {
        overlays: config
            .overlays
            .iter()
            .copied()
            .filter(|overlay| {
                stored.contains(overlay)
                    || request.extra_overlays.contains(overlay)
                    || (origin == ConfigOrigin::Fresh && !is_auto_detected(*overlay))
            })
            .collect(),
        waivers: config.waivers.clone(),
    })
}

/// Whether `[tool.xpd.doctor]` already records overlays the user chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfigOrigin {
    Stored,
    Fresh,
}

/// Resolves effective overlays from current inputs on every run.
///
/// Stored opt-in overlays and waivers survive; auto-detected overlays (`py314`) are recomputed from live
/// `pyproject.toml`; explicit CLI `--overlay` flags join, with a CLI backend replacing any stored backend;
/// newly detected live markers join unless they conflict with stored or CLI choices. A stored config keeps
/// its own build shape (backend or `pep723-script`) instead of adopting a detected one.
fn resolve_config(root: &Path, doc: &DocumentMut, request: &PlanRequest) -> Result<DoctorConfig> {
    let (mut overlays, waivers, origin) = match read_doctor_config(doc)? {
        LoadedConfig::Current(cfg) => (
            cfg.overlays
                .into_iter()
                .filter(|overlay| !is_auto_detected(*overlay))
                .collect::<BTreeSet<_>>(),
            cfg.waivers,
            ConfigOrigin::Stored,
        ),
        LoadedConfig::Absent => (BTreeSet::new(), Vec::new(), ConfigOrigin::Fresh),
    };
    for &overlay in &request.extra_overlays {
        if overlay.is_backend() {
            overlays.retain(|existing| !existing.is_backend());
        }
        overlays.insert(overlay);
    }
    validate_overlays(&overlays)?;
    for marker in detect_overlays(root, doc) {
        let build_shape = marker.is_backend() || marker == Overlay::Pep723Script;
        if build_shape && origin == ConfigOrigin::Stored {
            continue;
        }
        let mut candidate = overlays.clone();
        candidate.insert(marker);
        if validate_overlays(&candidate).is_ok() {
            overlays = candidate;
        }
    }
    Ok(DoctorConfig { overlays, waivers })
}

fn stamp_doctor_table(
    doc: &mut DocumentMut,
    config: &DoctorConfig,
    changes: &mut Vec<DoctorChange>,
) -> Result<()> {
    let config_changed = match read_doctor_config(doc)? {
        LoadedConfig::Current(existing) => existing != *config,
        LoadedConfig::Absent => true,
    };
    let stale_version_keys = doctor_table_has_stale_version_keys(doc);
    if !config_changed && !stale_version_keys {
        return Ok(());
    }
    if config_changed {
        write_doctor_config(doc, config)?;
    } else {
        strip_stale_version_keys(doc);
    }
    let overlays: Vec<&str> = config.overlays.iter().map(|o| o.as_str()).collect();
    changes.push(DoctorChange {
        id: "xpd:doctor-table".to_owned(),
        tool: "xpd",
        tier: PolicyTier::StrictCore,
        severity: DriftSeverity::Blocking,
        path: "tool.xpd.doctor".to_owned(),
        old: if stale_version_keys {
            "stale schema/revision keys".to_owned()
        } else {
            "<missing>".to_owned()
        },
        new: format!("overlays = [{}]", overlays.join(", ")),
        reason: "Record doctor overlays and waivers in [tool.xpd.doctor] and strip stale schema/revision keys.".to_owned(),
    });
    Ok(())
}

pub(super) fn project_uses_pytest(root: &Path, doc: &DocumentMut) -> bool {
    let has_native_pytest_table = nested_table(doc.as_table(), &["tool"])
        .and_then(|tool| tool.get("pytest"))
        .is_some_and(|item| match item {
            Item::Table(tbl) => !tbl.is_implicit() || tbl.iter().any(|(k, _)| k != "ini_options"),
            Item::Value(Value::InlineTable(tbl)) => {
                tbl.is_empty() || tbl.iter().any(|(k, _)| k != "ini_options")
            }
            _ => false,
        });
    has_native_pytest_table
        || dep_group_has_package(doc, "dev", "pytest")
        || root.join("tests").is_dir()
        || root.join("e2e").is_dir()
}

pub(super) fn severity_for(
    id: &str,
    tier: PolicyTier,
    waivers: &BTreeSet<String>,
) -> DriftSeverity {
    if waivers.contains(id) {
        return DriftSeverity::Waived;
    }
    match tier {
        PolicyTier::StrictCore | PolicyTier::ComposableOverlay => DriftSeverity::Blocking,
    }
}

/// Severity of one finding at the repo-relative `path`, honoring `waiver.files` globs.
///
/// Pass `None` for project-wide settings so that only unscoped waivers (`files = []`) apply.
pub(super) fn severity_for_path(
    id: &str,
    path: Option<&str>,
    tier: PolicyTier,
    waivers: &[Waiver],
) -> DriftSeverity {
    if waivers.iter().any(|w| w.id == id && w.matches_path(path)) {
        return DriftSeverity::Waived;
    }
    match tier {
        PolicyTier::StrictCore | PolicyTier::ComposableOverlay => DriftSeverity::Blocking,
    }
}

pub(super) fn ensure_path<'a>(root: &'a mut Table, path: &[&str]) -> Result<&'a mut Table> {
    let mut current = root;
    for segment in path {
        current = ensure_table(current, segment)?;
    }
    Ok(current)
}

#[expect(
    clippy::too_many_arguments,
    reason = "uniform TOML key planner records tier, waiver, and change metadata"
)]
pub(super) fn set_str_key(
    doc: &mut DocumentMut,
    path: &[&str],
    key: &str,
    expected: &str,
    tool: &'static str,
    id: &str,
    tier: PolicyTier,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
) -> Result<()> {
    let current = nested_table(doc.as_table(), path)
        .and_then(|t| t.get(key))
        .and_then(Item::as_str)
        .map(str::to_owned);
    if current.as_deref() == Some(expected) {
        return Ok(());
    }
    let severity = severity_for(id, tier, waivers);
    if severity != DriftSeverity::Waived {
        let table = ensure_path(doc.as_table_mut(), path)?;
        table.insert(key, toml_edit::value(expected));
    }
    changes.push(DoctorChange {
        id: id.to_owned(),
        tool,
        tier,
        severity,
        path: format!("{}.{key}", path.join(".")),
        old: current.unwrap_or_else(|| "<missing>".to_owned()),
        new: expected.to_owned(),
        reason: format!("Hold `{}.{key}` to `{expected}`.", path.join(".")),
    });
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "uniform TOML key planner records tier, waiver, and change metadata"
)]
pub(super) fn set_int_key(
    doc: &mut DocumentMut,
    path: &[&str],
    key: &str,
    expected: i64,
    tool: &'static str,
    id: &str,
    tier: PolicyTier,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
) -> Result<()> {
    let current = nested_table(doc.as_table(), path)
        .and_then(|t| t.get(key))
        .and_then(Item::as_integer);
    if current == Some(expected) {
        return Ok(());
    }
    let severity = severity_for(id, tier, waivers);
    if severity != DriftSeverity::Waived {
        let table = ensure_path(doc.as_table_mut(), path)?;
        table.insert(key, toml_edit::value(expected));
    }
    changes.push(DoctorChange {
        id: id.to_owned(),
        tool,
        tier,
        severity,
        path: format!("{}.{key}", path.join(".")),
        old: current.map_or_else(|| "<missing>".to_owned(), |v| v.to_string()),
        new: expected.to_string(),
        reason: format!("Hold `{}.{key}` to `{expected}`.", path.join(".")),
    });
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "uniform TOML key planner records tier, waiver, and change metadata"
)]
pub(super) fn set_bool_key(
    doc: &mut DocumentMut,
    path: &[&str],
    key: &str,
    expected: BoolTarget,
    tool: &'static str,
    id: &str,
    tier: PolicyTier,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
) -> Result<()> {
    let target = expected.as_bool();
    let current = nested_table(doc.as_table(), path)
        .and_then(|t| t.get(key))
        .and_then(Item::as_bool);
    if current == Some(target) {
        return Ok(());
    }
    let severity = severity_for(id, tier, waivers);
    if severity != DriftSeverity::Waived {
        let table = ensure_path(doc.as_table_mut(), path)?;
        table.insert(key, toml_edit::value(target));
    }
    changes.push(DoctorChange {
        id: id.to_owned(),
        tool,
        tier,
        severity,
        path: format!("{}.{key}", path.join(".")),
        old: current.map_or_else(|| "<missing>".to_owned(), |v| v.to_string()),
        new: target.to_string(),
        reason: format!("Hold `{}.{key}` to `{target}`.", path.join(".")),
    });
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "uniform TOML key planner records tier, waiver, and change metadata"
)]
pub(super) fn set_str_array_exact(
    doc: &mut DocumentMut,
    path: &[&str],
    key: &str,
    expected: &[&str],
    tool: &'static str,
    id: &str,
    tier: PolicyTier,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
) -> Result<()> {
    let current = read_string_array(doc, path, key);
    let expected_vec: Vec<String> = expected.iter().map(|s| (*s).to_owned()).collect();
    if current == expected_vec {
        return Ok(());
    }
    let severity = severity_for(id, tier, waivers);
    if severity != DriftSeverity::Waived {
        let table = ensure_path(doc.as_table_mut(), path)?;
        let mut arr = Array::new();
        for item in expected {
            arr.push(*item);
        }
        table.insert(key, toml_edit::value(arr));
    }
    changes.push(DoctorChange {
        id: id.to_owned(),
        tool,
        tier,
        severity,
        path: format!("{}.{key}", path.join(".")),
        old: format!("{current:?}"),
        new: format!("{expected:?}"),
        reason: format!("Hold `{}.{key}` to `{expected:?}`.", path.join(".")),
    });
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "uniform TOML key planner records tier, waiver, and change metadata"
)]
pub(super) fn ensure_str_array_items(
    doc: &mut DocumentMut,
    path: &[&str],
    key: &str,
    required: &[&str],
    tool: &'static str,
    id: &str,
    tier: PolicyTier,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
) -> Result<()> {
    let existing = read_string_array(doc, path, key);
    let missing: Vec<&str> = required
        .iter()
        .copied()
        .filter(|item| !existing.iter().any(|e| e == item))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let severity = severity_for(id, tier, waivers);
    if severity != DriftSeverity::Waived {
        let table = ensure_path(doc.as_table_mut(), path)?;
        ensure_array_contains(table, key, &missing)?;
    }
    changes.push(DoctorChange {
        id: id.to_owned(),
        tool,
        tier,
        severity,
        path: format!("{}.{key}", path.join(".")),
        old: format!("missing {} items", missing.len()),
        new: missing.join(", "),
        reason: format!(
            "Ensure `{}.{key}` includes required entries without removing user items.",
            path.join(".")
        ),
    });
    Ok(())
}

pub(super) fn ensure_array_contains(table: &mut Table, key: &str, values: &[&str]) -> Result<()> {
    if !table.contains_key(key) {
        table.insert(key, toml_edit::value(Array::new()));
    }
    let array = table
        .get_mut(key)
        .and_then(Item::as_array_mut)
        .with_context(|| format!("expected `{key}` to be a TOML array"))?;
    for &value in values {
        let present = array.iter().filter_map(Value::as_str).any(|s| s == value);
        if !present {
            array.push(value);
        }
    }
    Ok(())
}

pub(super) fn read_string_array(doc: &DocumentMut, path: &[&str], key: &str) -> Vec<String> {
    nested_table(doc.as_table(), path)
        .and_then(|t| t.get(key))
        .and_then(Item::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn dep_group_has_package(doc: &DocumentMut, group: &str, package: &str) -> bool {
    nested_table(doc.as_table(), &["dependency-groups"])
        .and_then(|g| g.get(group))
        .and_then(Item::as_array)
        .is_some_and(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .any(|spec| package_name_of(spec).eq_ignore_ascii_case(package))
        })
}

pub(super) fn dependency_mentions_package(doc: &DocumentMut, package: &str) -> bool {
    let in_deps = nested_table(doc.as_table(), &["project"])
        .and_then(|p| p.get("dependencies"))
        .and_then(Item::as_array)
        .is_some_and(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .any(|spec| package_name_of(spec).eq_ignore_ascii_case(package))
        });
    if in_deps {
        return true;
    }
    if let Some(groups) = nested_table(doc.as_table(), &["dependency-groups"]) {
        for (_, item) in groups.iter() {
            if let Some(arr) = item.as_array()
                && arr
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|spec| package_name_of(spec).eq_ignore_ascii_case(package))
            {
                return true;
            }
        }
    }
    false
}

pub(super) fn package_name_of(spec: &str) -> &str {
    spec.trim()
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
        .next()
        .unwrap_or("")
}

pub(super) fn unscoped_waiver_ids(waivers: &[Waiver]) -> BTreeSet<String> {
    waivers
        .iter()
        .filter(|w| w.files.is_empty())
        .map(|w| w.id.clone())
        .collect()
}

/// Directories skipped when scanning a repository for forbidden standalone tool configs.
const STANDALONE_CONFIG_SKIP_DIRS: &[&str] = &[
    ".git",
    ".venv",
    "venv",
    "target",
    "__pycache__",
    "node_modules",
    ".pytest_cache",
    ".ruff_cache",
    ".mypy_cache",
    ".tox",
    ".nox",
    ".eggs",
    "dist",
    "build",
    "samples",
    "rule-tests",
    "rule-tests-statements",
];

/// Returns sorted repo-relative paths of unignored standalone tool config files anywhere under `root`.
///
/// Respects `.gitignore` via `ignore::WalkBuilder` so vendored/scratch corpora stay out, while
/// visiting hidden filenames such as `.ruff.toml` and skipping hidden or fixture directories.
pub(super) fn find_standalone_config_files(root: &Path, names: &[&str]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let walker = ignore::WalkBuilder::new(root)
        .hidden(false)
        .filter_entry(|entry| {
            if entry.depth() == 0 {
                return true;
            }
            if entry.file_type().is_some_and(|ft| ft.is_dir()) {
                let Some(name) = entry.file_name().to_str() else {
                    return false;
                };
                return !STANDALONE_CONFIG_SKIP_DIRS.contains(&name) && !name.starts_with('.');
            }
            true
        })
        .build();
    for entry in walker.flatten() {
        if entry.depth() == 0 || !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        let Some(name) = entry.file_name().to_str() else {
            continue;
        };
        if names.contains(&name)
            && let Ok(rel) = entry.path().strip_prefix(root)
        {
            found.push(rel.to_path_buf());
        }
    }
    found.sort();
    found
}

pub(super) fn item_display(item: &Item) -> String {
    item.to_string().trim().to_owned()
}

fn unified_diff(name: &str, before: &str, after: &str) -> String {
    if before == after {
        return String::new();
    }
    let mut out = String::new();
    let _ = writeln!(out, "--- a/{name}");
    let _ = writeln!(out, "+++ b/{name}");
    let old_lines: Vec<&str> = before.lines().collect();
    let new_lines: Vec<&str> = after.lines().collect();
    let mut i = 0;
    let mut j = 0;
    while i < old_lines.len() || j < new_lines.len() {
        if i < old_lines.len() && j < new_lines.len() && old_lines[i] == new_lines[j] {
            i += 1;
            j += 1;
        } else if i < old_lines.len()
            && (j >= new_lines.len() || !new_lines[j..].contains(&old_lines[i]))
        {
            let _ = writeln!(out, "-{}", old_lines[i]);
            i += 1;
        } else {
            let _ = writeln!(out, "+{}", new_lines[j]);
            j += 1;
        }
    }
    out
}
