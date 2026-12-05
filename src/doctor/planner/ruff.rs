//! Ruff lint, format, banned-API, and per-file-ignore planning for `xpd doctor`.

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::Result;
use toml_edit::{DocumentMut, InlineTable, Item, Value};

use super::super::config::{Overlay, nested_table};
use super::super::overlays::compose;
use super::super::spec::{EffectiveSpec, strict_core};
use super::{
    BoolTarget, DoctorChange, DoctorConflict, DriftSeverity, PolicyTier, bool_target,
    ensure_array_contains, ensure_path, ensure_str_array_items, find_standalone_config_files,
    read_string_array, set_bool_key, set_int_key, set_str_array_exact, set_str_key, severity_for,
};

/// Strict Ruff rule codes that cannot be silently ignored without an explicit waiver.
const PROTECTED_RUFF_RULES: &[&str] = &[
    "TC", "TC004", "TC005", "TID251", "PGH003", "PT", "RUF043", "RUF061", "RUF100", "PYI010",
    "PYI033", "RUF045",
];

pub(super) fn plan_ruff(
    root: &Path,
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
    conflicts: &mut Vec<DoctorConflict>,
) -> Result<()> {
    for rel in find_standalone_config_files(root, &["ruff.toml", ".ruff.toml"]) {
        let rel_text = rel.to_string_lossy().replace('\\', "/");
        conflicts.push(DoctorConflict {
            file: rel,
            message: format!(
                "ruff:standalone-config: `{rel_text}` shadows `[tool.ruff]` in `pyproject.toml`; consolidate Ruff settings into `pyproject.toml` and delete `{rel_text}`"
            ),
            severity: DriftSeverity::Blocking,
        });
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
    set_str_array_exact(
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

/// Root `banned-api` path managed by `xpd doctor`.
const BANNED_API_PATH: &[&str] = &["tool", "ruff", "lint", "flake8-tidy-imports", "banned-api"];

/// Banned-API keys strict core no longer bans; removed from root `banned-api` regardless of message.
const RETIRED_BANNED_APIS: &[&str] = &["pytest.skip"];

/// Keys that must leave root `banned-api`: retired strict-core bans plus `py314` bans while `py314` is inactive.
fn retired_banned_api_keys(spec: &EffectiveSpec) -> Result<Vec<String>> {
    let mut keys: Vec<String> = RETIRED_BANNED_APIS
        .iter()
        .map(|api| (*api).to_owned())
        .collect();
    if !spec.overlays.contains(&Overlay::Py314) {
        let core = strict_core().ruff.banned_api;
        let py314 = compose(&BTreeSet::from([Overlay::Py314]))?.ruff.banned_api;
        keys.extend(py314.into_keys().filter(|api| !core.contains_key(api)));
    }
    Ok(keys)
}

/// Removes retired and inactive overlay keys from root `banned-api`, recording one blocking change per key.
fn plan_ruff_retired_banned_api(
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
) -> Result<()> {
    for api in retired_banned_api_keys(spec)? {
        let present = nested_table(doc.as_table(), BANNED_API_PATH)
            .is_some_and(|table| table.contains_key(&api));
        if !present {
            continue;
        }
        let id = format!("ruff:banned-api-retired:{api}");
        let severity = severity_for(&id, PolicyTier::StrictCore, waivers);
        if severity != DriftSeverity::Waived {
            ensure_path(doc.as_table_mut(), BANNED_API_PATH)?.remove(&api);
        }
        changes.push(DoctorChange {
            id,
            tool: "ruff",
            tier: PolicyTier::StrictCore,
            severity,
            path: format!("tool.ruff.lint.flake8-tidy-imports.banned-api.{api}"),
            old: "banned".to_owned(),
            new: "<removed>".to_owned(),
            reason: format!(
                "`{api}` is no longer banned by the active doctor policy; remove the stale key."
            ),
        });
    }
    Ok(())
}

fn plan_ruff_banned_api(
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
) -> Result<()> {
    plan_ruff_retired_banned_api(doc, spec, waivers, changes)?;
    let path = BANNED_API_PATH;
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

pub(super) fn has_banned_mock_import(line: &str) -> bool {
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
