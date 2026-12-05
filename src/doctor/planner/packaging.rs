//! Packaging, build-backend, `uv`, and dependency-group planning for `xpd doctor`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use toml_edit::{Array, DocumentMut, Item, Value};

use super::super::config::{ensure_table, nested_table};
use super::super::spec::EffectiveSpec;
use super::{
    DoctorChange, DoctorConflict, DriftSeverity, PolicyTier, dep_group_has_package,
    dependency_mentions_package, ensure_array_contains, item_display, package_name_of,
    project_uses_pytest, severity_for,
};

pub(super) fn plan_packaging(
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

fn has_any_py_typed(root: &Path) -> bool {
    let Ok(entries) = fs::read_dir(root.join("src")) else {
        return false;
    };
    entries
        .flatten()
        .any(|entry| entry.path().join("py.typed").is_file())
}
