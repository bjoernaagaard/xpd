//! `pytest` configuration, addopts sanitization, and managed test file planning for `xpd doctor`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use toml_edit::{Array, DocumentMut, Item};

use super::super::config::nested_table;
use super::super::spec::{CONFTEST_REQUIRED_MARKERS, EffectiveSpec};
use super::{
    BoolTarget, DoctorChange, DoctorConflict, DriftSeverity, ManagedFile, PolicyTier, PytestUsage,
    bool_target, ensure_array_contains, ensure_path, ensure_str_array_items, read_string_array,
    set_bool_key, set_str_key, severity_for, toml_quote,
};

#[expect(
    clippy::too_many_arguments,
    reason = "pytest planning coordinates TOML edits, conflict checks, and managed test files"
)]
pub(super) fn plan_pytest(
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
