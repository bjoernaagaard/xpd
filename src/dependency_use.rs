//! `untangle/unused-dependency`: distributions a project declares and no production or script
//! file imports, read from the venv's `.dist-info` metadata without starting Python.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::catalog::Catalog;
use crate::fix_spec::FixPlanKind;
use crate::report::{Issue, Position};
use crate::syntax::Root;
use crate::venv::Distributions;
use crate::zones::{Zone, classify_file_zone};

/// The rule name inside the `untangle` pack.
const RULE: &str = "unused-dependency";

/// One requirement string from `[project].dependencies` or an extra, with where it is written.
struct Declared {
    name: String,
    table: String,
    line: usize,
}

/// One warning per declared distribution that the venv has and that no production or script
/// file under the project imports or names as a dotted module string. A distribution the venv
/// lacks, or a project without a venv, stays silent. A package that a package check of an
/// installed library asks for, such as plotly for `pandas/missing-plotly`, counts as used.
pub(crate) fn unused(
    catalog: &Catalog,
    installed: &Distributions,
    root: &Path,
) -> Result<Vec<Issue>> {
    let Some(pack) = catalog.packs.iter().find(|pack| pack.module == "untangle") else {
        return Ok(Vec::new());
    };
    let Some(rule) = catalog
        .active_rules(pack)
        .find(|rule| rule.id.name() == RULE)
    else {
        return Ok(Vec::new());
    };
    let Some(pyproject) = crate::package_check::nearest_pyproject(root) else {
        return Ok(Vec::new());
    };
    let text = fs::read_to_string(&pyproject)
        .with_context(|| format!("cannot read {}", pyproject.display()))?;
    let declared = declared(&text)?;
    if declared.is_empty() {
        return Ok(Vec::new());
    }
    let project = pyproject.parent().unwrap_or(root);
    let used = used_names(project)?;
    let required = required_by_package_checks(installed);
    let file = pyproject
        .strip_prefix(root)
        .unwrap_or(&pyproject)
        .to_path_buf();
    Ok(declared
        .into_iter()
        .filter(|dep| !required.contains(&normalized(&dep.name)))
        .filter_map(|dep| {
            let modules = installed.modules_of(&dep.name)?;
            let importable: Vec<&String> = modules.iter().filter(|m| is_identifier(m)).collect();
            if importable.is_empty() || importable.iter().any(|m| used.contains(m.as_str())) {
                return None;
            }
            Some(Issue {
                id: rule.id.clone(),
                category: pack.rule_category(),
                file: file.clone(),
                position: Some(Position {
                    line: dep.line,
                    column: 1,
                }),
                primary_span: None,
                severity: rule.severity_under(catalog.style),
                message: format!(
                    "{} is declared in {} but no production or script file imports {}.",
                    dep.name,
                    dep.table,
                    importable
                        .iter()
                        .map(|m| m.as_str())
                        .collect::<Vec<_>>()
                        .join(" or ")
                ),
                fix: None,
                fix_plan: Some(FixPlanKind::RemoveProjectDependency),
                help: pack.page(RULE),
                related: Vec::new(),
                symbol: Some(dep.name),
            })
        })
        .collect())
}

/// The distributions `[project].dependencies` and `[project.optional-dependencies]` declare,
/// each with the line its requirement string sits on.
fn declared(text: &str) -> Result<Vec<Declared>> {
    let doc: toml_edit::DocumentMut = text.parse().context("cannot parse pyproject.toml")?;
    let Some(project) = doc.get("project").and_then(toml_edit::Item::as_table_like) else {
        return Ok(Vec::new());
    };
    let mut arrays: Vec<(String, &toml_edit::Array)> = Vec::new();
    if let Some(deps) = project
        .get("dependencies")
        .and_then(toml_edit::Item::as_array)
    {
        arrays.push(("[project].dependencies".to_owned(), deps));
    }
    if let Some(extras) = project
        .get("optional-dependencies")
        .and_then(toml_edit::Item::as_table_like)
    {
        for (extra, item) in extras.iter() {
            if let Some(deps) = item.as_array() {
                arrays.push((format!("[project.optional-dependencies].{extra}"), deps));
            }
        }
    }
    let start = text.find("[project]").unwrap_or(0);
    let mut out = Vec::new();
    for (table, array) in arrays {
        for requirement in array.iter().filter_map(toml_edit::Value::as_str) {
            let name = requirement_name(requirement);
            if name.is_empty() {
                continue;
            }
            out.push(Declared {
                name: name.to_owned(),
                table: table.clone(),
                line: line_of(text, start, requirement).unwrap_or(1),
            });
        }
    }
    Ok(out)
}

/// The one-based line of the first quoted `requirement` at or after byte `start`.
fn line_of(text: &str, start: usize, requirement: &str) -> Option<usize> {
    let at = [format!("\"{requirement}\""), format!("'{requirement}'")]
        .iter()
        .filter_map(|quoted| text[start..].find(quoted.as_str()))
        .min()?;
    Some(text[..start + at].matches('\n').count() + 1)
}

/// The distribution name at the front of a PEP 508 requirement, before extras, versions and
/// markers.
fn requirement_name(requirement: &str) -> &str {
    let end = requirement
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
        .unwrap_or(requirement.len());
    requirement[..end].trim()
}

/// Every top-level name that a production or script Python file under `project` imports or
/// writes as a dotted module string such as `"plugin_pkg.loader"`.
fn used_names(project: &Path) -> Result<HashSet<String>> {
    let files =
        crate::source::files_under(project, &[PathBuf::from(".")], crate::source::is_python)?;
    let mut used = HashSet::new();
    for file in files {
        if !matches!(classify_file_zone(&file), Zone::Production | Zone::Script) {
            continue;
        }
        let Ok(text) = fs::read_to_string(project.join(&file)) else {
            continue;
        };
        collect_names(&crate::syntax::parse(&text), &mut used);
    }
    Ok(used)
}

fn collect_names(root: &Root, used: &mut HashSet<String>) {
    for node in root.root().dfs() {
        match &*node.kind() {
            "import_statement" => {
                for name in node.field_children("name") {
                    let dotted = name.field("name").unwrap_or(name);
                    push_first(&dotted.text(), used);
                }
            }
            "import_from_statement" => {
                if let Some(module) = node.field("module_name")
                    && module.kind() == "dotted_name"
                {
                    push_first(&module.text(), used);
                }
            }
            "string_content" => {
                let text = node.text();
                if text.contains('.') && text.split('.').all(is_identifier) {
                    push_first(&text, used);
                }
            }
            _ => {}
        }
    }
}

fn push_first(dotted: &str, used: &mut HashSet<String>) {
    if let Some(first) = dotted.split('.').next()
        && is_identifier(first)
    {
        used.insert(first.to_owned());
    }
}

/// The normalized names of the packages that a package check of an installed library asks the
/// project to have, whether or not `--rule` selects that check.
fn required_by_package_checks(installed: &Distributions) -> HashSet<String> {
    crate::pack::package_check_packages(installed)
        .iter()
        .map(|package| normalized(package))
        .collect()
}

fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn normalized(name: &str) -> String {
    name.to_ascii_lowercase().replace(['-', '.'], "_")
}
