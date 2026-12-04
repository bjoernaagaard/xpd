//! Migration from legacy `[tool.xpd.profile]` (schema 6) to `[tool.xpd.doctor]` (schema 7).

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use toml_edit::{DocumentMut, Item, Table};

use super::config::{
    DoctorConfig, LEGACY_TABLE, Overlay, REVISION, SCHEMA, Waiver, nested_table, validate_overlays,
};

/// Ruff rules now ignored in `StrictCore` by default so legacy exceptions for them are pruned.
const CORE_IGNORED_RUFF: &[&str] = &[
    "COM812", "E501", "CPY", "D1", "D100", "D101", "D102", "D103", "D104", "D105", "D106", "D107",
    "D401", "EM", "EM101", "EM102", "TRY003", "TD", "TD001", "TD002", "TD003", "TD004", "TD005",
    "TD006", "TD007", "C901", "PLR0912", "PLR0913", "PLR0915", "PLR0917", "PLR2004", "TC001",
    "TC002", "TC003", "FBT003", "S603", "S607",
];

/// Summary of migrating a legacy `[tool.xpd.profile]` table to schema 7.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MigrationReport {
    /// Legacy revision recorded in `[tool.xpd.profile]`, if present.
    pub legacy_revision: Option<i64>,
    /// Legacy kind recorded in `[tool.xpd.profile]`, if present.
    pub legacy_kind: Option<String>,
    /// Resulting schema-7 configuration ready to write to `[tool.xpd.doctor]`.
    pub config: DoctorConfig,
    /// Legacy exception identifiers pruned because the new core or inferred overlays already satisfy them.
    pub pruned_exceptions: Vec<String>,
}

/// Detects and migrates `[tool.xpd.profile]` into a schema-7 [`DoctorConfig`], returning `None` when no legacy table exists.
///
/// # Errors
///
/// Returns an error if legacy overlay inference or remaining waiver validation fails.
pub fn migrate_legacy_profile(root: &Path, doc: &DocumentMut) -> Result<Option<MigrationReport>> {
    let Some(legacy) = nested_table(doc.as_table(), &LEGACY_TABLE) else {
        return Ok(None);
    };
    let legacy_revision = legacy.get("revision").and_then(Item::as_integer);
    let legacy_kind = legacy.get("kind").and_then(Item::as_str).map(str::to_owned);

    let mut overlays = BTreeSet::new();
    if let Some(kind) = legacy_kind.as_deref() {
        match kind {
            "library" => {
                overlays.insert(Overlay::PureLib);
            }
            "application" | "pipeline" => {
                if has_project_scripts(doc) {
                    overlays.insert(Overlay::CliApp);
                }
            }
            "script" => {
                overlays.insert(Overlay::Pep723Script);
            }
            other => {
                ensure!(
                    !other.trim().is_empty(),
                    "[tool.xpd.profile].kind cannot be empty"
                );
            }
        }
    }

    if !overlays.contains(&Overlay::Pep723Script) {
        if let Some(backend) = infer_backend(root, doc) {
            overlays.insert(backend);
        } else {
            overlays.insert(Overlay::UvBuild);
        }
    }

    if uses_scientific_stack(doc) {
        overlays.insert(Overlay::Scientific);
    }

    validate_overlays(&overlays)?;

    let mut waivers = Vec::new();
    let mut pruned_exceptions = Vec::new();
    if let Some(item) = legacy.get("exceptions")
        && let Some(aot) = item.as_array_of_tables()
    {
        for entry in aot {
            classify_legacy_exception(entry, &overlays, &mut waivers, &mut pruned_exceptions)?;
        }
    }

    Ok(Some(MigrationReport {
        legacy_revision,
        legacy_kind,
        config: DoctorConfig {
            schema: SCHEMA,
            revision: REVISION,
            overlays,
            waivers,
        },
        pruned_exceptions,
    }))
}

fn classify_legacy_exception(
    entry: &Table,
    overlays: &BTreeSet<Overlay>,
    waivers: &mut Vec<Waiver>,
    pruned: &mut Vec<String>,
) -> Result<()> {
    let tool = entry
        .get("tool")
        .and_then(Item::as_str)
        .context("[tool.xpd.profile.exceptions].tool must be a string")?;
    let id = entry
        .get("id")
        .and_then(Item::as_str)
        .context("[tool.xpd.profile.exceptions].id must be a string")?;
    let reason = entry
        .get("reason")
        .and_then(Item::as_str)
        .unwrap_or_default()
        .to_owned();
    let mut files = Vec::new();
    if let Some(item) = entry.get("files")
        && let Some(array) = item.as_array()
    {
        for value in array {
            if let Some(glob) = value.as_str() {
                files.push(glob.to_owned());
            }
        }
    }
    let namespaced = format!("{tool}:{id}");
    if is_satisfied_by_defaults(tool, id, overlays) {
        pruned.push(namespaced);
        return Ok(());
    }
    let waiver = Waiver {
        id: namespaced,
        reason,
        files,
    };
    waiver.validate()?;
    waivers.push(waiver);
    Ok(())
}

fn is_satisfied_by_defaults(tool: &str, id: &str, overlays: &BTreeSet<Overlay>) -> bool {
    if tool != "ruff" {
        return false;
    }
    if CORE_IGNORED_RUFF.contains(&id) {
        return true;
    }
    if id == "ANN401" && !overlays.contains(&Overlay::PureLib) {
        return true;
    }
    if matches!(id, "T20" | "T201" | "T203") && overlays.contains(&Overlay::CliApp) {
        return true;
    }
    if matches!(
        id,
        "N803" | "N806" | "PD010" | "PD013" | "PERF401" | "TRY004"
    ) && overlays.contains(&Overlay::Scientific)
    {
        return true;
    }
    false
}

fn has_project_scripts(doc: &DocumentMut) -> bool {
    nested_table(doc.as_table(), &["project", "scripts"]).is_some_and(|table| !table.is_empty())
}

fn infer_backend(root: &Path, doc: &DocumentMut) -> Option<Overlay> {
    if let Some(backend) = nested_table(doc.as_table(), &["build-system"])
        .and_then(|bs| bs.get("build-backend"))
        .and_then(Item::as_str)
        .and_then(Overlay::from_build_backend)
    {
        return Some(backend);
    }
    if root.join("Cargo.toml").is_file() {
        return Some(Overlay::Maturin);
    }
    if root.join("CMakeLists.txt").is_file()
        || nested_table(doc.as_table(), &["tool", "scikit-build"]).is_some()
    {
        return Some(Overlay::ScikitBuildCore);
    }
    if root.join("meson.build").is_file() {
        return Some(Overlay::MesonPython);
    }
    None
}

fn uses_scientific_stack(doc: &DocumentMut) -> bool {
    let scientific = [
        "numpy",
        "scipy",
        "pandas",
        "geopandas",
        "torch",
        "scikit-learn",
        "polars",
    ];
    let Some(deps) = nested_table(doc.as_table(), &["project"])
        .and_then(|proj| proj.get("dependencies"))
        .and_then(Item::as_array)
    else {
        return false;
    };
    deps.iter().filter_map(|v| v.as_str()).any(|spec| {
        let lower = spec.to_ascii_lowercase();
        let pkg = lower
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
            .next()
            .unwrap_or_default();
        scientific.contains(&pkg)
    })
}
