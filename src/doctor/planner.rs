//! Tokio-free analyzer and non-destructive `toml_edit` planner for `xpd doctor`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Serialize;
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, Value};

use super::config::{
    DoctorConfig, LoadedConfig, Overlay, Waiver, doctor_table_has_stale_version_keys, ensure_table,
    nested_table, read_doctor_config, strip_stale_version_keys, unknown_doctor_keys,
    validate_overlays, write_doctor_config,
};
use super::overlays::{compose, detect_overlays};
use super::spec::{CONFTEST_REQUIRED_MARKERS, EffectiveSpec};

/// Strict Ruff rule codes that cannot be silently ignored without an explicit waiver.
const PROTECTED_RUFF_RULES: &[&str] = &[
    "TC", "TC004", "TC005", "TID251", "PGH003", "PT", "RUF043", "RUF061", "RUF100", "PYI010",
    "PYI033", "RUF045",
];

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
enum PytestUsage {
    Active,
    Absent,
}

/// Target boolean value for a TOML setting without passing raw `bool` parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoolTarget {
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

    let mut doc: DocumentMut = pyproject_before
        .as_deref()
        .unwrap_or("")
        .parse()
        .context("cannot parse pyproject.toml")?;

    let mut config = resolve_config(root, &doc, request)?;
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

    let spec = compose(&config.overlays)?;
    let mut changes = Vec::new();
    let mut conflicts = Vec::new();
    let mut managed_files = Vec::new();
    reject_legacy_profile(&doc, &mut conflicts);
    reject_unknown_doctor_keys(&doc, &mut conflicts);

    let waiver_ids: BTreeSet<String> = config.waivers.iter().map(|w| w.id.clone()).collect();
    let uses_pytest = if project_uses_pytest(root, &doc) {
        PytestUsage::Active
    } else {
        PytestUsage::Absent
    };

    plan_packaging(
        root,
        &mut doc,
        &spec,
        &waiver_ids,
        &mut changes,
        &mut conflicts,
    )?;
    plan_ruff(
        root,
        &mut doc,
        &spec,
        &waiver_ids,
        &mut changes,
        &mut conflicts,
    )?;
    plan_ty(
        root,
        &mut doc,
        &spec,
        &waiver_ids,
        &mut changes,
        &mut conflicts,
    )?;
    plan_pytest(
        root,
        &mut doc,
        &spec,
        uses_pytest,
        &waiver_ids,
        &mut changes,
        &mut conflicts,
        &mut managed_files,
    )?;
    scan_python_sources(root, &waiver_ids, &mut conflicts)?;

    stamp_doctor_table(&mut doc, &config, &mut changes)?;

    let pyproject_after = doc.to_string();
    let diff = unified_diff(
        "pyproject.toml",
        pyproject_before.as_deref().unwrap_or(""),
        &pyproject_after,
    );

    Ok(DoctorPlan {
        root: root.to_path_buf(),
        overlays: config.overlays,
        waivers: config.waivers,
        changes,
        conflicts,
        managed_files,
        bench_hints: spec.bench_hints.clone(),
        advice_notes: spec.advice_notes.clone(),
        diff,
        pyproject_before,
        pyproject_after,
        spec,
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

fn resolve_config(root: &Path, doc: &DocumentMut, request: &PlanRequest) -> Result<DoctorConfig> {
    let mut config = match read_doctor_config(doc)? {
        LoadedConfig::Current(cfg) => cfg,
        LoadedConfig::Absent => DoctorConfig {
            overlays: detect_overlays(root, doc),
            waivers: Vec::new(),
        },
    };
    for &overlay in &request.extra_overlays {
        if overlay.is_backend() {
            config.overlays.retain(|existing| !existing.is_backend());
        }
        config.overlays.insert(overlay);
    }
    validate_overlays(&config.overlays)?;
    Ok(config)
}

fn plan_packaging(
    root: &Path,
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
    conflicts: &mut Vec<DoctorConflict>,
) -> Result<()> {
    if !spec.packaging.tool_only_pyproject {
        plan_build_backend(doc, spec, waivers, changes)?;
        plan_project_metadata(root, doc, spec, waivers, changes, conflicts)?;
    }
    plan_uv_table(doc, spec, waivers, changes)?;
    plan_dependency_groups(root, doc, spec, waivers, changes, conflicts)?;
    if spec.packaging.require_container_files {
        for name in ["Dockerfile", ".dockerignore"] {
            if !root.join(name).is_file() {
                conflicts.push(DoctorConflict {
                    file: PathBuf::from(name),
                    message: format!("container overlay expects `{name}` at the repository root"),
                    severity: DriftSeverity::Advisory,
                });
            }
        }
    }
    Ok(())
}

fn plan_build_backend(
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
) -> Result<()> {
    let Some(backend) = spec.packaging.backend else {
        return Ok(());
    };
    let Some(expected_module) = backend.build_backend_module() else {
        return Ok(());
    };
    let current = nested_table(doc.as_table(), &["build-system"])
        .and_then(|bs| bs.get("build-backend"))
        .and_then(Item::as_str)
        .map(str::to_owned);
    if current.as_deref() == Some(expected_module) {
        return Ok(());
    }
    if current.is_none() && nested_table(doc.as_table(), &["project"]).is_none() {
        return Ok(());
    }
    let id = "packaging:build-backend".to_owned();
    let severity = severity_for(&id, PolicyTier::ComposableOverlay, waivers);
    if severity != DriftSeverity::Waived {
        let bs = ensure_table(doc.as_table_mut(), "build-system")?;
        if let Some(reqs) = backend.build_backend_requires()
            && current.is_none()
        {
            let mut arr = Array::new();
            for req in reqs {
                arr.push(*req);
            }
            bs.insert("requires", toml_edit::value(arr));
        }
        bs.insert("build-backend", toml_edit::value(expected_module));
    }
    changes.push(DoctorChange {
        id,
        tool: "uv",
        tier: PolicyTier::ComposableOverlay,
        severity,
        path: "build-system.build-backend".to_owned(),
        old: current.unwrap_or_else(|| "<missing>".to_owned()),
        new: expected_module.to_owned(),
        reason: format!("Align build backend with `{}` overlay.", backend.as_str()),
    });
    Ok(())
}

fn plan_project_metadata(
    root: &Path,
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
    conflicts: &mut Vec<DoctorConflict>,
) -> Result<()> {
    let Some(project) = nested_table(doc.as_table(), &["project"]) else {
        return Ok(());
    };
    let req_py = project
        .get("requires-python")
        .and_then(Item::as_str)
        .map(str::to_owned);
    if let Some(ref floor) = req_py {
        if floor.contains('<') {
            let id = "packaging:no-python-upper-bound".to_owned();
            conflicts.push(DoctorConflict {
                file: PathBuf::from("pyproject.toml"),
                message: format!(
                    "`project.requires-python = \"{floor}\"` sets a speculative upper bound; remove `<...`"
                ),
                severity: severity_for(&id, PolicyTier::StrictCore, waivers),
            });
        }
    } else {
        let id = "packaging:requires-python".to_owned();
        let severity = severity_for(&id, PolicyTier::StrictCore, waivers);
        if severity != DriftSeverity::Waived {
            let proj = ensure_table(doc.as_table_mut(), "project")?;
            proj.insert(
                "requires-python",
                toml_edit::value(spec.packaging.python_floor.as_str()),
            );
        }
        changes.push(DoctorChange {
            id,
            tool: "uv",
            tier: PolicyTier::StrictCore,
            severity,
            path: "project.requires-python".to_owned(),
            old: "<missing>".to_owned(),
            new: spec.packaging.python_floor.clone(),
            reason: "Declare explicit Python floor without upper cap.".to_owned(),
        });
    }

    if spec.packaging.require_pep639_license {
        let has_license = nested_table(doc.as_table(), &["project"])
            .and_then(|p| p.get("license"))
            .is_some();
        if !has_license {
            conflicts.push(DoctorConflict {
                file: PathBuf::from("pyproject.toml"),
                message: "pure-lib overlay requires PEP 639 `project.license` and `project.license-files`"
                    .to_owned(),
                severity: DriftSeverity::Advisory,
            });
        }
    }
    if spec.packaging.require_py_typed && !has_any_py_typed(root) {
        conflicts.push(DoctorConflict {
            file: PathBuf::from("src"),
            message: "pure-lib overlay recommends shipping PEP 561 `src/<pkg>/py.typed`".to_owned(),
            severity: DriftSeverity::Advisory,
        });
    }
    Ok(())
}

fn plan_uv_table(
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
) -> Result<()> {
    let current_excl = nested_table(doc.as_table(), &["tool", "uv"])
        .and_then(|uv| uv.get("exclude-newer"))
        .map(item_display);
    let expected_excl = format!("\"{}\"", spec.packaging.exclude_newer);
    if current_excl.as_deref() != Some(expected_excl.as_str()) {
        let id = "uv:exclude-newer".to_owned();
        let severity = severity_for(&id, PolicyTier::StrictCore, waivers);
        if severity != DriftSeverity::Waived {
            let tool = ensure_table(doc.as_table_mut(), "tool")?;
            let uv = ensure_table(tool, "uv")?;
            uv.insert(
                "exclude-newer",
                toml_edit::value(spec.packaging.exclude_newer.as_str()),
            );
        }
        changes.push(DoctorChange {
            id,
            tool: "uv",
            tier: PolicyTier::StrictCore,
            severity,
            path: "tool.uv.exclude-newer".to_owned(),
            old: current_excl.unwrap_or_else(|| "<missing>".to_owned()),
            new: expected_excl,
            reason: "Enforce 3-day supply-chain cooldown on dependency resolution.".to_owned(),
        });
    }

    let has_ty_override = nested_table(doc.as_table(), &["tool", "uv", "exclude-newer-package"])
        .and_then(|t| t.get("ty"))
        .is_some();
    if !has_ty_override {
        let id = "uv:exclude-newer-package:ty".to_owned();
        let severity = severity_for(&id, PolicyTier::ComposableOverlay, waivers);
        if severity != DriftSeverity::Waived {
            let pkg_table =
                ensure_path(doc.as_table_mut(), &["tool", "uv", "exclude-newer-package"])?;
            pkg_table.insert("ty", toml_edit::value(false));
        }
        changes.push(DoctorChange {
            id,
            tool: "uv",
            tier: PolicyTier::ComposableOverlay,
            severity,
            path: "tool.uv.exclude-newer-package.ty".to_owned(),
            old: "<missing>".to_owned(),
            new: "false".to_owned(),
            reason: "Allow freshly published `ty>=1.1.0` under the global 3-day `exclude-newer` cooldown."
                .to_owned(),
        });
    }

    let current_idx = nested_table(doc.as_table(), &["tool", "uv"])
        .and_then(|uv| uv.get("index-strategy"))
        .and_then(Item::as_str)
        .map(str::to_owned);
    if current_idx.as_deref() != Some(spec.packaging.index_strategy.as_str()) {
        let id = "uv:index-strategy".to_owned();
        let severity = severity_for(&id, PolicyTier::StrictCore, waivers);
        if severity != DriftSeverity::Waived {
            let tool = ensure_table(doc.as_table_mut(), "tool")?;
            let uv = ensure_table(tool, "uv")?;
            uv.insert(
                "index-strategy",
                toml_edit::value(spec.packaging.index_strategy.as_str()),
            );
        }
        changes.push(DoctorChange {
            id,
            tool: "uv",
            tier: PolicyTier::StrictCore,
            severity,
            path: "tool.uv.index-strategy".to_owned(),
            old: current_idx.unwrap_or_else(|| "<missing>".to_owned()),
            new: spec.packaging.index_strategy.clone(),
            reason: "Pin `first-index` strategy to prevent dependency confusion.".to_owned(),
        });
    }

    let has_dev_default = nested_table(doc.as_table(), &["tool", "uv"])
        .and_then(|uv| uv.get("default-groups"))
        .and_then(Item::as_array)
        .is_some_and(|arr| arr.iter().filter_map(Value::as_str).any(|g| g == "dev"));
    if !has_dev_default {
        let id = "uv:default-groups".to_owned();
        let severity = severity_for(&id, PolicyTier::StrictCore, waivers);
        if severity != DriftSeverity::Waived {
            let tool = ensure_table(doc.as_table_mut(), "tool")?;
            let uv = ensure_table(tool, "uv")?;
            ensure_array_contains(uv, "default-groups", &["dev"])?;
        }
        changes.push(DoctorChange {
            id,
            tool: "uv",
            tier: PolicyTier::StrictCore,
            severity,
            path: "tool.uv.default-groups".to_owned(),
            old: "<missing dev>".to_owned(),
            new: "[\"dev\"]".to_owned(),
            reason: "Include `dev` in `[tool.uv].default-groups`.".to_owned(),
        });
    }
    Ok(())
}

fn plan_dependency_groups(
    root: &Path,
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
    conflicts: &mut Vec<DoctorConflict>,
) -> Result<()> {
    for forbidden in &spec.pytest.forbidden_plugins {
        if dependency_mentions_package(doc, forbidden) {
            let id = format!("pytest:forbid-plugin:{forbidden}");
            conflicts.push(DoctorConflict {
                file: PathBuf::from("pyproject.toml"),
                message: format!("forbidden test plugin `{forbidden}` declared in dependencies"),
                severity: severity_for(&id, PolicyTier::StrictCore, waivers),
            });
        }
    }

    if spec.packaging.tool_only_pyproject {
        return Ok(());
    }

    let uses_pytest = project_uses_pytest(root, doc);
    let mut missing_dev = Vec::new();
    for (pkg, req) in &spec.packaging.dev_requirements {
        if pkg == "pytest" && !uses_pytest {
            continue;
        }
        if !dep_group_has_package(doc, "dev", pkg) {
            missing_dev.push(req.clone());
        }
    }
    if !missing_dev.is_empty() {
        let id = "uv:dev-group".to_owned();
        let severity = severity_for(&id, PolicyTier::StrictCore, waivers);
        if severity != DriftSeverity::Waived {
            let groups = ensure_table(doc.as_table_mut(), "dependency-groups")?;
            let refs: Vec<&str> = missing_dev.iter().map(String::as_str).collect();
            ensure_array_contains(groups, "dev", &refs)?;
        }
        changes.push(DoctorChange {
            id,
            tool: "uv",
            tier: PolicyTier::StrictCore,
            severity,
            path: "dependency-groups.dev".to_owned(),
            old: "<missing required tools>".to_owned(),
            new: missing_dev.join(", "),
            reason: "Declare bounded dev toolchain requirements locked in `uv.lock`.".to_owned(),
        });
    }

    for (group, reqs) in &spec.packaging.extra_groups {
        let missing: Vec<&str> = reqs
            .iter()
            .filter(|req| !dep_group_has_package(doc, group, package_name_of(req)))
            .map(String::as_str)
            .collect();
        if !missing.is_empty() {
            let id = format!("uv:group:{group}");
            let severity = severity_for(&id, PolicyTier::ComposableOverlay, waivers);
            if severity != DriftSeverity::Waived {
                let groups = ensure_table(doc.as_table_mut(), "dependency-groups")?;
                ensure_array_contains(groups, group, &missing)?;
            }
            changes.push(DoctorChange {
                id,
                tool: "uv",
                tier: PolicyTier::ComposableOverlay,
                severity,
                path: format!("dependency-groups.{group}"),
                old: "<missing overlay deps>".to_owned(),
                new: missing.join(", "),
                reason: format!("Populate composable `{group}` dependency group."),
            });
        }
    }
    Ok(())
}

fn plan_ruff(
    root: &Path,
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
    conflicts: &mut Vec<DoctorConflict>,
) -> Result<()> {
    for shadow in ["ruff.toml", ".ruff.toml"] {
        if root.join(shadow).is_file() {
            conflicts.push(DoctorConflict {
                file: PathBuf::from(shadow),
                message: format!(
                    "`{shadow}` shadows `[tool.ruff]` in `pyproject.toml`; keep root Ruff settings in `pyproject.toml`"
                ),
                severity: DriftSeverity::Blocking,
            });
        }
    }

    let r = &spec.ruff;
    set_int_key(
        doc,
        &["tool", "ruff"],
        "line-length",
        r.line_length,
        "ruff",
        "ruff:line-length",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;
    set_int_key(
        doc,
        &["tool", "ruff"],
        "indent-width",
        r.indent_width,
        "ruff",
        "ruff:indent-width",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;
    set_str_key(
        doc,
        &["tool", "ruff"],
        "required-version",
        &r.required_version,
        "ruff",
        "ruff:required-version",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;
    set_bool_key(
        doc,
        &["tool", "ruff"],
        "fix",
        bool_target!(r.fix),
        "ruff",
        "ruff:fix",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;
    set_bool_key(
        doc,
        &["tool", "ruff"],
        "unsafe-fixes",
        bool_target!(r.unsafe_fixes),
        "ruff",
        "ruff:unsafe-fixes",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;
    set_bool_key(
        doc,
        &["tool", "ruff"],
        "force-exclude",
        bool_target!(r.force_exclude),
        "ruff",
        "ruff:force-exclude",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;
    set_bool_key(
        doc,
        &["tool", "ruff"],
        "respect-gitignore",
        bool_target!(r.respect_gitignore),
        "ruff",
        "ruff:respect-gitignore",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;

    plan_ruff_lint(doc, spec, waivers, changes)?;
    plan_ruff_format(doc, spec, waivers, changes)?;
    Ok(())
}

fn plan_ruff_lint(
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
) -> Result<()> {
    let r = &spec.ruff;
    let lint_path = &["tool", "ruff", "lint"];

    let select_refs: Vec<&str> = r.select.iter().map(String::as_str).collect();
    set_str_array_exact(
        doc,
        lint_path,
        "select",
        &select_refs,
        "ruff",
        "ruff:lint.select",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;
    set_bool_key(
        doc,
        lint_path,
        "preview",
        bool_target!(r.preview),
        "ruff",
        "ruff:lint.preview",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;
    set_bool_key(
        doc,
        lint_path,
        "explicit-preview-rules",
        bool_target!(r.explicit_preview_rules),
        "ruff",
        "ruff:lint.explicit-preview-rules",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;
    set_str_key(
        doc,
        lint_path,
        "dummy-variable-rgx",
        &r.dummy_variable_rgx,
        "ruff",
        "ruff:lint.dummy-variable-rgx",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;

    let ext_refs: Vec<&str> = r.extend_select.iter().map(String::as_str).collect();
    ensure_str_array_items(
        doc,
        lint_path,
        "extend-select",
        &ext_refs,
        "ruff",
        "ruff:lint.extend-select",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;

    plan_ruff_ignores(doc, spec, waivers, changes)?;

    let unfix_refs: Vec<&str> = r.unfixable.iter().map(String::as_str).collect();
    ensure_str_array_items(
        doc,
        lint_path,
        "unfixable",
        &unfix_refs,
        "ruff",
        "ruff:lint.unfixable",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;

    plan_ruff_lint_plugins(doc, spec, waivers, changes)?;
    plan_ruff_banned_api(doc, spec, waivers, changes)?;
    plan_ruff_per_file_ignores(doc, spec, waivers, changes)?;
    Ok(())
}

fn plan_ruff_lint_plugins(
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
) -> Result<()> {
    let r = &spec.ruff;
    set_str_key(
        doc,
        &["tool", "ruff", "lint", "pydocstyle"],
        "convention",
        &r.pydocstyle_convention,
        "ruff",
        "ruff:pydocstyle.convention",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;
    set_bool_key(
        doc,
        &["tool", "ruff", "lint", "flake8-annotations"],
        "mypy-init-return",
        bool_target!(r.mypy_init_return),
        "ruff",
        "ruff:mypy-init-return",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;
    set_bool_key(
        doc,
        &["tool", "ruff", "lint", "flake8-unused-arguments"],
        "ignore-variadic-names",
        bool_target!(r.ignore_variadic_names),
        "ruff",
        "ruff:ignore-variadic-names",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;
    set_str_key(
        doc,
        &["tool", "ruff", "lint", "flake8-tidy-imports"],
        "ban-relative-imports",
        &r.ban_relative_imports,
        "ruff",
        "ruff:ban-relative-imports",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;
    Ok(())
}

fn plan_ruff_ignores(
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
) -> Result<()> {
    let lint_path = &["tool", "ruff", "lint"];
    let mut forbidden_found: Vec<String> = Vec::new();
    let current_ignores = read_string_array(doc, lint_path, "ignore");
    for code in &current_ignores {
        let is_protected = PROTECTED_RUFF_RULES.contains(&code.as_str())
            || (code == "ANN401" && spec.overlays.contains(&Overlay::PureLib));
        if is_protected && !waivers.contains(&format!("ruff:{code}")) {
            forbidden_found.push(code.clone());
        }
    }
    if !forbidden_found.is_empty() {
        let id = format!("ruff:forbid-ignore:{}", forbidden_found.join(","));
        let severity = severity_for(&id, PolicyTier::StrictCore, waivers);
        if severity != DriftSeverity::Waived {
            let table = ensure_path(doc.as_table_mut(), lint_path)?;
            if let Some(arr) = table.get_mut("ignore").and_then(Item::as_array_mut) {
                arr.retain(|v| {
                    v.as_str()
                        .is_none_or(|s| !forbidden_found.iter().any(|bad| bad == s))
                });
            }
        }
        changes.push(DoctorChange {
            id,
            tool: "ruff",
            tier: PolicyTier::StrictCore,
            severity,
            path: "tool.ruff.lint.ignore".to_owned(),
            old: forbidden_found.join(", "),
            new: "<removed>".to_owned(),
            reason: "Protected Ruff strict-core rules (including `TC`, `TC004`, `TID251`, `PGH003`) cannot be ignored without a waiver."
                .to_owned(),
        });
    }

    let required: Vec<&str> = spec.ruff.ignore.iter().map(String::as_str).collect();
    ensure_str_array_items(
        doc,
        lint_path,
        "ignore",
        &required,
        "ruff",
        "ruff:lint.ignore",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;
    Ok(())
}

fn plan_ruff_banned_api(
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
) -> Result<()> {
    let path = &["tool", "ruff", "lint", "flake8-tidy-imports", "banned-api"];
    let mut missing = Vec::new();
    for (api, msg) in &spec.ruff.banned_api {
        let exists = nested_table(doc.as_table(), path)
            .and_then(|t| t.get(api))
            .is_some();
        if !exists {
            let id = format!("ruff:banned-api:{api}");
            let severity = severity_for(&id, PolicyTier::StrictCore, waivers);
            if severity != DriftSeverity::Waived {
                let table = ensure_path(doc.as_table_mut(), path)?;
                let mut entry = InlineTable::new();
                entry.insert("msg", Value::from(msg.as_str()));
                table.insert(api, Item::Value(Value::InlineTable(entry)));
            }
            missing.push((id, api.clone(), severity));
        }
    }
    for (id, api, severity) in missing {
        changes.push(DoctorChange {
            id,
            tool: "ruff",
            tier: PolicyTier::StrictCore,
            severity,
            path: format!("tool.ruff.lint.flake8-tidy-imports.banned-api.{api}"),
            old: "<missing>".to_owned(),
            new: "banned".to_owned(),
            reason: format!("Mechanically enforce policy ban on `{api}`."),
        });
    }
    Ok(())
}

fn plan_ruff_per_file_ignores(
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
) -> Result<()> {
    let path = &["tool", "ruff", "lint", "per-file-ignores"];
    for (glob, codes) in &spec.ruff.per_file_ignores {
        let existing = nested_table(doc.as_table(), path)
            .and_then(|t| t.get(glob))
            .and_then(Item::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let missing: Vec<&str> = codes
            .iter()
            .filter(|code| !existing.iter().any(|e| e == *code))
            .map(String::as_str)
            .collect();
        if !missing.is_empty() {
            let id = format!("ruff:per-file-ignores:{glob}");
            let severity = severity_for(&id, PolicyTier::StrictCore, waivers);
            if severity != DriftSeverity::Waived {
                let table = ensure_path(doc.as_table_mut(), path)?;
                ensure_array_contains(table, glob, &missing)?;
            }
            changes.push(DoctorChange {
                id,
                tool: "ruff",
                tier: PolicyTier::StrictCore,
                severity,
                path: format!("tool.ruff.lint.per-file-ignores.\"{glob}\""),
                old: existing.join(", "),
                new: missing.join(", "),
                reason: "Align baseline per-file-ignores while preserving custom patterns."
                    .to_owned(),
            });
        }
    }
    Ok(())
}

fn plan_ruff_format(
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
) -> Result<()> {
    let r = &spec.ruff;
    let fmt = &["tool", "ruff", "format"];
    set_bool_key(
        doc,
        fmt,
        "preview",
        bool_target!(r.format_preview),
        "ruff",
        "ruff:format.preview",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;
    set_str_key(
        doc,
        fmt,
        "quote-style",
        &r.quote_style,
        "ruff",
        "ruff:format.quote-style",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;
    set_str_key(
        doc,
        fmt,
        "indent-style",
        &r.indent_style,
        "ruff",
        "ruff:format.indent-style",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;
    set_str_key(
        doc,
        fmt,
        "nested-string-quote-style",
        &r.nested_string_quote_style,
        "ruff",
        "ruff:format.nested-string-quote-style",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;
    set_bool_key(
        doc,
        fmt,
        "skip-magic-trailing-comma",
        bool_target!(r.skip_magic_trailing_comma),
        "ruff",
        "ruff:format.skip-magic-trailing-comma",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;
    set_str_key(
        doc,
        fmt,
        "line-ending",
        &r.line_ending,
        "ruff",
        "ruff:format.line-ending",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;
    set_bool_key(
        doc,
        fmt,
        "docstring-code-format",
        bool_target!(r.docstring_code_format),
        "ruff",
        "ruff:format.docstring-code-format",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;
    set_str_key(
        doc,
        fmt,
        "docstring-code-line-length",
        &r.docstring_code_line_length,
        "ruff",
        "ruff:format.docstring-code-line-length",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;
    Ok(())
}

fn plan_ty(
    root: &Path,
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
    conflicts: &mut Vec<DoctorConflict>,
) -> Result<()> {
    if root.join("ty.toml").is_file() {
        conflicts.push(DoctorConflict {
            file: PathBuf::from("ty.toml"),
            message: "`ty.toml` shadows `[tool.ty]` in `pyproject.toml`; consolidate into `pyproject.toml`"
                .to_owned(),
            severity: DriftSeverity::Blocking,
        });
    }

    let ty = &spec.ty;
    set_bool_key(
        doc,
        &["tool", "ty", "terminal"],
        "error-on-warning",
        bool_target!(ty.error_on_warning),
        "ty",
        "ty:terminal.error-on-warning",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;
    set_bool_key(
        doc,
        &["tool", "ty", "analysis"],
        "respect-type-ignore-comments",
        bool_target!(ty.respect_type_ignore_comments),
        "ty",
        "ty:analysis.respect-type-ignore-comments",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;

    if let Some(ref project) = ty.project_manager_project {
        set_str_key(
            doc,
            &["tool", "ty", "project-manager"],
            "project",
            project,
            "ty",
            "ty:project-manager.project",
            PolicyTier::StrictCore,
            waivers,
            changes,
        )?;
    }
    plan_ty_overlay_settings(doc, spec, waivers, changes)?;

    for (rule, level) in &ty.rules {
        let id = format!("ty:{rule}");
        set_str_key(
            doc,
            &["tool", "ty", "rules"],
            rule,
            level,
            "ty",
            &id,
            PolicyTier::StrictCore,
            waivers,
            changes,
        )?;
    }

    plan_ty_overrides(doc, spec, waivers, changes)?;
    Ok(())
}

fn plan_ty_overlay_settings(
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
) -> Result<()> {
    let ty = &spec.ty;
    if let Some(ref script) = ty.project_manager_script {
        set_str_key(
            doc,
            &["tool", "ty", "project-manager"],
            "script",
            script,
            "ty",
            "ty:project-manager.script",
            PolicyTier::ComposableOverlay,
            waivers,
            changes,
        )?;
    }
    if let Some(ref rti) = ty.return_type_inference {
        set_str_key(
            doc,
            &["tool", "ty", "analysis"],
            "return-type-inference",
            rti,
            "ty",
            "ty:analysis.return-type-inference",
            PolicyTier::ComposableOverlay,
            waivers,
            changes,
        )?;
    }
    if let Some(sgn) = ty.strict_generic_narrowing {
        set_bool_key(
            doc,
            &["tool", "ty", "analysis"],
            "strict-generic-narrowing",
            bool_target!(sgn),
            "ty",
            "ty:analysis.strict-generic-narrowing",
            PolicyTier::ComposableOverlay,
            waivers,
            changes,
        )?;
    }
    if let Some(ses) = ty.strict_equality_semantics {
        set_bool_key(
            doc,
            &["tool", "ty", "analysis"],
            "strict-equality-semantics",
            bool_target!(ses),
            "ty",
            "ty:analysis.strict-equality-semantics",
            PolicyTier::ComposableOverlay,
            waivers,
            changes,
        )?;
    }
    if let Some(ref baseline) = ty.baseline {
        set_str_key(
            doc,
            &["tool", "ty"],
            "baseline",
            baseline,
            "ty",
            "ty:baseline",
            PolicyTier::ComposableOverlay,
            waivers,
            changes,
        )?;
    }
    Ok(())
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

fn plan_ty_overrides(
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
) -> Result<()> {
    for expected in &spec.ty.overrides {
        let present = nested_table(doc.as_table(), &["tool", "ty"])
            .and_then(|ty| ty.get("overrides"))
            .and_then(Item::as_array_of_tables)
            .is_some_and(|aot| {
                aot.iter().any(|tbl| {
                    let inc: Vec<String> = tbl
                        .get("include")
                        .and_then(Item::as_array)
                        .map(|a| {
                            a.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_owned)
                                .collect()
                        })
                        .unwrap_or_default();
                    let rules_match = expected.rules.iter().all(|(k, v)| {
                        tbl.get("rules")
                            .and_then(Item::as_table_like)
                            .and_then(|r| r.get(k))
                            .and_then(Item::as_str)
                            == Some(v.as_str())
                    });
                    inc == expected.include && rules_match
                })
            });
        if !present {
            let id = format!("ty:override:{}", expected.include.join(","));
            let severity = severity_for(&id, PolicyTier::StrictCore, waivers);
            if severity != DriftSeverity::Waived {
                let ty_table = ensure_path(doc.as_table_mut(), &["tool", "ty"])?;
                if !ty_table.contains_key("overrides") {
                    ty_table.insert(
                        "overrides",
                        Item::ArrayOfTables(toml_edit::ArrayOfTables::new()),
                    );
                }
                if let Some(aot) = ty_table
                    .get_mut("overrides")
                    .and_then(Item::as_array_of_tables_mut)
                {
                    let mut entry = Table::new();
                    let mut inc = Array::new();
                    for pat in &expected.include {
                        inc.push(pat.as_str());
                    }
                    entry.insert("include", toml_edit::value(inc));
                    let mut rules_inline = InlineTable::new();
                    for (k, v) in &expected.rules {
                        rules_inline.insert(k, Value::from(v.as_str()));
                    }
                    entry.insert("rules", Item::Value(Value::InlineTable(rules_inline)));
                    aot.push(entry);
                }
            }
            changes.push(DoctorChange {
                id,
                tool: "ty",
                tier: PolicyTier::StrictCore,
                severity,
                path: "tool.ty.overrides".to_owned(),
                old: "<missing override>".to_owned(),
                new: expected.include.join(", "),
                reason: "Ensure Ruff-vs-ty stub and boundary ownership override is active."
                    .to_owned(),
            });
        }
    }
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "pytest planning coordinates TOML edits, conflict checks, and managed test files"
)]
fn plan_pytest(
    root: &Path,
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    uses_pytest: PytestUsage,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
    conflicts: &mut Vec<DoctorConflict>,
    managed_files: &mut Vec<ManagedFile>,
) -> Result<()> {
    if uses_pytest == PytestUsage::Absent {
        return Ok(());
    }

    migrate_pytest_ini_options(doc, waivers, changes)?;

    let pt = &spec.pytest;
    let pt_path = &["tool", "pytest"];

    set_str_key(
        doc,
        pt_path,
        "minversion",
        &pt.minversion,
        "pytest",
        "pytest:minversion",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;
    set_bool_key(
        doc,
        pt_path,
        "strict",
        bool_target!(pt.strict),
        "pytest",
        "pytest:strict",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;
    set_str_key(
        doc,
        pt_path,
        "empty_parameter_set_mark",
        &pt.empty_parameter_set_mark,
        "pytest",
        "pytest:empty_parameter_set_mark",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;

    let fw_refs: Vec<&str> = pt
        .filterwarnings_required
        .iter()
        .map(String::as_str)
        .collect();
    ensure_str_array_items(
        doc,
        pt_path,
        "filterwarnings",
        &fw_refs,
        "pytest",
        "pytest:filterwarnings",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;

    let mk_refs: Vec<&str> = pt.markers_required.iter().map(String::as_str).collect();
    ensure_str_array_items(
        doc,
        pt_path,
        "markers",
        &mk_refs,
        "pytest",
        "pytest:markers",
        PolicyTier::StrictCore,
        waivers,
        changes,
    )?;

    let current_testpaths = read_string_array(doc, pt_path, "testpaths");
    if current_testpaths.is_empty() {
        let tp_refs: Vec<&str> = pt.default_testpaths.iter().map(String::as_str).collect();
        ensure_str_array_items(
            doc,
            pt_path,
            "testpaths",
            &tp_refs,
            "pytest",
            "pytest:testpaths",
            PolicyTier::StrictCore,
            waivers,
            changes,
        )?;
    }

    plan_pytest_addopts_and_forbids(doc, spec, waivers, changes, conflicts)?;

    let testpaths = read_string_array(doc, pt_path, "testpaths");
    let test_dir = testpaths
        .first()
        .cloned()
        .unwrap_or_else(|| "tests".to_owned());
    if root.join(&test_dir).is_dir() {
        plan_managed_test_files(root, doc, spec, &test_dir, waivers, changes, managed_files)?;
    }
    Ok(())
}

fn migrate_pytest_ini_options(
    doc: &mut DocumentMut,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
) -> Result<()> {
    let legacy_items: Vec<(String, Item)> =
        nested_table(doc.as_table(), &["tool", "pytest", "ini_options"])
            .map(|tbl| tbl.iter().map(|(k, v)| (k.to_owned(), v.clone())).collect())
            .unwrap_or_default();
    if legacy_items.is_empty() {
        return Ok(());
    }
    let id = "pytest:native-toml-table".to_owned();
    let severity = severity_for(&id, PolicyTier::StrictCore, waivers);
    if severity != DriftSeverity::Waived {
        let pt_table = ensure_path(doc.as_table_mut(), &["tool", "pytest"])?;
        pt_table.remove("ini_options");
        for (k, v) in legacy_items {
            if !pt_table.contains_key(&k) {
                pt_table.insert(&k, v);
            }
        }
    }
    changes.push(DoctorChange {
        id,
        tool: "pytest",
        tier: PolicyTier::StrictCore,
        severity,
        path: "tool.pytest.ini_options".to_owned(),
        old: "[tool.pytest.ini_options]".to_owned(),
        new: "[tool.pytest]".to_owned(),
        reason: "Migrate legacy ini_options table to native pytest 9 `[tool.pytest]`.".to_owned(),
    });
    Ok(())
}

fn plan_pytest_addopts_and_forbids(
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
    conflicts: &mut Vec<DoctorConflict>,
) -> Result<()> {
    let pt_path = &["tool", "pytest"];
    let mut current_opts = strip_forbidden_pytest_addopts(doc, spec, waivers, changes)?;
    let has_no_doctest = current_opts.iter().any(|t| t == "-p no:doctest")
        || current_opts
            .windows(2)
            .any(|w| w[0] == "-p" && w[1] == "no:doctest");
    let mut missing_opts = Vec::new();
    for required in ["-ra", "--import-mode=importlib"] {
        if !current_opts.iter().any(|t| t == required) {
            missing_opts.push(required);
        }
    }
    if !has_no_doctest {
        missing_opts.push("-p");
        missing_opts.push("no:doctest");
    }
    if !missing_opts.is_empty() {
        let id = "pytest:addopts".to_owned();
        let severity = severity_for(&id, PolicyTier::StrictCore, waivers);
        if severity != DriftSeverity::Waived {
            let tbl = ensure_path(doc.as_table_mut(), pt_path)?;
            ensure_array_contains(tbl, "addopts", &missing_opts)?;
            current_opts.extend(missing_opts.iter().map(|s| (*s).to_owned()));
        }
        changes.push(DoctorChange {
            id,
            tool: "pytest",
            tier: PolicyTier::StrictCore,
            severity,
            path: "tool.pytest.addopts".to_owned(),
            old: current_opts.join(" "),
            new: missing_opts.join(" "),
            reason: "Require `-ra`, `--import-mode=importlib`, and `-p no:doctest`.".to_owned(),
        });
    }
    check_pytest_forbidden_settings(doc, spec, waivers, conflicts);
    Ok(())
}

fn strip_forbidden_pytest_addopts(
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
) -> Result<Vec<String>> {
    let pt_path = &["tool", "pytest"];
    let pt = &spec.pytest;
    let mut current_opts = read_string_array(doc, pt_path, "addopts");
    let mut bad_opts = Vec::new();
    let mut i = 0;
    while i < current_opts.len() {
        let token = &current_opts[i];
        let is_no_warnings = token == "-p no:warnings"
            || (token == "-p" && current_opts.get(i + 1).is_some_and(|n| n == "no:warnings"));
        let is_forbidden = is_forbidden_addopt(token, &pt.forbidden_addopts);
        if is_no_warnings {
            bad_opts.push("-p no:warnings".to_owned());
            if token == "-p" {
                i += 1;
            }
        } else if is_forbidden {
            bad_opts.push(token.clone());
        }
        i += 1;
    }
    if !bad_opts.is_empty() {
        let id = format!("pytest:forbid-addopts:{}", bad_opts.join(","));
        let severity = severity_for(&id, PolicyTier::StrictCore, waivers);
        if severity != DriftSeverity::Waived {
            let mut cleaned = Vec::new();
            let mut j = 0;
            while j < current_opts.len() {
                let token = &current_opts[j];
                if token == "-p" && current_opts.get(j + 1).is_some_and(|n| n == "no:warnings") {
                    j += 2;
                    continue;
                }
                if token != "-p no:warnings" && !is_forbidden_addopt(token, &pt.forbidden_addopts) {
                    cleaned.push(token.clone());
                }
                j += 1;
            }
            current_opts = cleaned;
            let tbl = ensure_path(doc.as_table_mut(), pt_path)?;
            let mut arr = Array::new();
            for opt in &current_opts {
                arr.push(opt.as_str());
            }
            tbl.insert("addopts", toml_edit::value(arr));
        }
        changes.push(DoctorChange {
            id,
            tool: "pytest",
            tier: PolicyTier::StrictCore,
            severity,
            path: "tool.pytest.addopts".to_owned(),
            old: bad_opts.join(", "),
            new: "<removed>".to_owned(),
            reason: "Remove forbidden pytest flags (including `--noconftest`, retries, warnings suppression, and coverage/xdist in addopts)."
                .to_owned(),
        });
    }
    Ok(current_opts)
}

fn is_forbidden_addopt(token: &str, forbidden: &[String]) -> bool {
    forbidden.iter().any(|bad| {
        token == bad
            || token.starts_with(&format!("{bad}="))
            || (bad == "-n" && token.starts_with("-n"))
    })
}

fn check_pytest_forbidden_settings(
    doc: &DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    conflicts: &mut Vec<DoctorConflict>,
) {
    let pt_path = &["tool", "pytest"];
    let pt = &spec.pytest;
    let Some(tbl) = nested_table(doc.as_table(), pt_path) else {
        return;
    };
    for key in &pt.forbidden_settings {
        if tbl.get(key).is_some() {
            conflicts.push(DoctorConflict {
                file: PathBuf::from("pyproject.toml"),
                message: format!("forbidden `[tool.pytest]` setting `{key}`"),
                severity: severity_for(
                    &format!("pytest:forbid:{key}"),
                    PolicyTier::StrictCore,
                    waivers,
                ),
            });
        }
    }
    for key in &pt.forbidden_false_settings {
        if tbl.get(key).and_then(Item::as_bool) == Some(false) {
            conflicts.push(DoctorConflict {
                file: PathBuf::from("pyproject.toml"),
                message: format!("`[tool.pytest].{key} = false` weakens strict testing"),
                severity: severity_for(
                    &format!("pytest:forbid-false:{key}"),
                    PolicyTier::StrictCore,
                    waivers,
                ),
            });
        }
    }
}

fn plan_managed_test_files(
    root: &Path,
    doc: &DocumentMut,
    spec: &EffectiveSpec,
    test_dir: &str,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
    managed_files: &mut Vec<ManagedFile>,
) -> Result<()> {
    let conftest_rel = PathBuf::from(test_dir).join("conftest.py");
    let conftest_abs = root.join(&conftest_rel);
    let before_conftest = if conftest_abs.is_file() {
        Some(fs::read_to_string(&conftest_abs)?)
    } else {
        None
    };
    let has_guard = before_conftest.as_deref().is_some_and(|text| {
        CONFTEST_REQUIRED_MARKERS
            .iter()
            .all(|marker| text.contains(marker))
    });
    if !has_guard {
        let id = "pytest:conftest-monkeypatch-guard".to_owned();
        let severity = severity_for(&id, PolicyTier::StrictCore, waivers);
        let after = match &before_conftest {
            Some(existing) if !existing.trim().is_empty() => {
                format!(
                    "{}\n\n{}",
                    existing.trim_end(),
                    spec.pytest.conftest_guard_source
                )
            }
            _ => spec.pytest.conftest_guard_source.clone(),
        };
        if severity != DriftSeverity::Waived {
            managed_files.push(ManagedFile {
                path: conftest_rel.clone(),
                before: before_conftest,
                after,
                reason: "Enforce monkeypatch ban at pytest collection and fixture setup."
                    .to_owned(),
            });
        }
        changes.push(DoctorChange {
            id,
            tool: "pytest",
            tier: PolicyTier::StrictCore,
            severity,
            path: conftest_rel.display().to_string(),
            old: "<missing monkeypatch guard>".to_owned(),
            new: "MonkeypatchPolicyError hooks".to_owned(),
            reason: "Block direct, transitive, autouse, and dynamic `monkeypatch` fixture usage."
                .to_owned(),
        });
    }

    let test_ruff_rel = PathBuf::from(test_dir).join("ruff.toml");
    let test_ruff_abs = root.join(&test_ruff_rel);
    let before_ruff = if test_ruff_abs.is_file() {
        Some(fs::read_to_string(&test_ruff_abs)?)
    } else {
        None
    };
    let expected_test_ruff = render_test_ruff_toml(doc, spec);
    if before_ruff.as_deref() != Some(expected_test_ruff.as_str()) {
        let id = "pytest:test-ruff-sleep-bans".to_owned();
        let severity = severity_for(&id, PolicyTier::StrictCore, waivers);
        if severity != DriftSeverity::Waived {
            managed_files.push(ManagedFile {
                path: test_ruff_rel.clone(),
                before: before_ruff,
                after: expected_test_ruff,
                reason: "Extend root banned-api entries with test-scoped sync/async sleep bans."
                    .to_owned(),
            });
        }
        changes.push(DoctorChange {
            id,
            tool: "ruff",
            tier: PolicyTier::StrictCore,
            severity,
            path: test_ruff_rel.display().to_string(),
            old: "<missing or drifted>".to_owned(),
            new: "managed test ruff.toml".to_owned(),
            reason: "Ban `time.sleep`, `asyncio.sleep`, `anyio.sleep`, and `trio.sleep` inside tests while inheriting all root `banned-api` rules."
                .to_owned(),
        });
    }
    Ok(())
}

fn render_test_ruff_toml(doc: &DocumentMut, spec: &EffectiveSpec) -> String {
    let mut merged: BTreeMap<String, String> = spec.ruff.banned_api.clone();
    if let Some(root_banned) = nested_table(
        doc.as_table(),
        &["tool", "ruff", "lint", "flake8-tidy-imports", "banned-api"],
    ) {
        for (api, item) in root_banned.iter() {
            let msg = item
                .as_table_like()
                .and_then(|t| t.get("msg"))
                .and_then(Item::as_str)
                .unwrap_or("Banned by project policy.");
            merged.insert(api.to_owned(), msg.to_owned());
        }
    }
    for (api, msg) in &spec.pytest.test_sleep_banned_api {
        merged.insert(api.clone(), msg.clone());
    }
    let mut out =
        String::from("extend = \"../pyproject.toml\"\n\n[lint.flake8-tidy-imports.banned-api]\n");
    for (api, msg) in merged {
        let _ = writeln!(out, "\"{api}\".msg = {}", toml_quote(&msg));
    }
    out
}

fn scan_python_sources(
    root: &Path,
    waivers: &BTreeSet<String>,
    conflicts: &mut Vec<DoctorConflict>,
) -> Result<()> {
    let files = crate::source::python_files(std::slice::from_ref(&root.to_path_buf()))?;
    for path in files {
        let rel = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
        if rel
            .components()
            .next()
            .and_then(|c| c.as_os_str().to_str())
            .is_some_and(|first| {
                matches!(first, "samples" | "rule-tests" | "rule-tests-statements")
            })
        {
            continue;
        }
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        for (idx, line) in content.lines().enumerate() {
            let line_no = idx + 1;
            if has_bare_type_ignore(line) && !waivers.contains("ty:blanket-ignore-comment") {
                conflicts.push(DoctorConflict {
                    file: rel.clone(),
                    message: format!(
                        "{}:{line_no}: bare `# type: ignore` violates strict typing policy",
                        rel.display()
                    ),
                    severity: DriftSeverity::Blocking,
                });
            }
            if has_banned_mock_import(line) && !waivers.contains("ruff:banned-api:unittest.mock") {
                conflicts.push(DoctorConflict {
                    file: rel.clone(),
                    message: format!(
                        "{}:{line_no}: forbidden mock import violates strict test policy",
                        rel.display()
                    ),
                    severity: DriftSeverity::Blocking,
                });
            }
        }
    }
    Ok(())
}

fn has_bare_type_ignore(line: &str) -> bool {
    let Some(pos) = line.find("# type: ignore") else {
        return false;
    };
    let rest = line[pos + "# type: ignore".len()..].trim_start();
    !rest.starts_with('[')
}

fn has_banned_mock_import(line: &str) -> bool {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        return false;
    }
    trimmed.starts_with("import unittest.mock")
        || trimmed.starts_with("from unittest.mock ")
        || trimmed.starts_with("from unittest import mock")
        || trimmed.starts_with("import pytest_mock")
        || trimmed.starts_with("from pytest_mock ")
}

fn project_uses_pytest(root: &Path, doc: &DocumentMut) -> bool {
    nested_table(doc.as_table(), &["tool", "pytest"]).is_some()
        || nested_table(doc.as_table(), &["tool", "pytest", "ini_options"]).is_some()
        || dep_group_has_package(doc, "dev", "pytest")
        || root.join("tests").is_dir()
        || root.join("e2e").is_dir()
}

fn has_any_py_typed(root: &Path) -> bool {
    let Ok(entries) = fs::read_dir(root.join("src")) else {
        return false;
    };
    entries
        .flatten()
        .any(|entry| entry.path().join("py.typed").is_file())
}

fn severity_for(id: &str, tier: PolicyTier, waivers: &BTreeSet<String>) -> DriftSeverity {
    if waivers.contains(id) {
        return DriftSeverity::Waived;
    }
    match tier {
        PolicyTier::StrictCore | PolicyTier::ComposableOverlay => DriftSeverity::Blocking,
    }
}

fn ensure_path<'a>(root: &'a mut Table, path: &[&str]) -> Result<&'a mut Table> {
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
fn set_str_key(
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
fn set_int_key(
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
fn set_bool_key(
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
fn set_str_array_exact(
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
fn ensure_str_array_items(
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

fn ensure_array_contains(table: &mut Table, key: &str, values: &[&str]) -> Result<()> {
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

fn read_string_array(doc: &DocumentMut, path: &[&str], key: &str) -> Vec<String> {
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

fn dep_group_has_package(doc: &DocumentMut, group: &str, package: &str) -> bool {
    nested_table(doc.as_table(), &["dependency-groups"])
        .and_then(|g| g.get(group))
        .and_then(Item::as_array)
        .is_some_and(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .any(|spec| package_name_of(spec).eq_ignore_ascii_case(package))
        })
}

fn dependency_mentions_package(doc: &DocumentMut, package: &str) -> bool {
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

fn package_name_of(spec: &str) -> &str {
    spec.trim()
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
        .next()
        .unwrap_or("")
}

fn item_display(item: &Item) -> String {
    item.to_string().trim().to_owned()
}

fn toml_quote(text: &str) -> String {
    Value::from(text).to_string()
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
