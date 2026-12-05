//! `ty` type-checker configuration, overrides, and Python source scanning for `xpd doctor`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, Value};

use super::super::config::nested_table;
use super::super::spec::EffectiveSpec;
use super::{
    BoolTarget, DoctorChange, DoctorConflict, DriftSeverity, PolicyTier, bool_target, ensure_path,
    set_bool_key, set_str_key, severity_for,
};

pub(super) fn plan_ty(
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

pub(super) fn scan_python_sources(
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
            if super::ruff::has_banned_mock_import(line)
                && !waivers.contains("ruff:banned-api:unittest.mock")
            {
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
