//! `untangle/unused-dependency`: distributions a project declares and nothing in it imports,
//! invokes, configures or names, read from the venv's `.dist-info` metadata without starting
//! Python.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::catalog::Catalog;
use crate::fix_spec::FixPlanKind;
use crate::report::{Issue, Position};
use crate::syntax::Root;
use crate::venv::{Distributions, EntryPoints, normalized};
use crate::zones::{Zone, classify_file_zone};

/// The rule name inside the `untangle` pack.
const RULE: &str = "unused-dependency";

/// One requirement string from `[project].dependencies` or an extra, with where it is written.
struct Declared {
    name: String,
    table: String,
    line: usize,
}

/// One warning per declared distribution that the venv has and that the project never uses. A
/// distribution counts as used when a production or script file imports it or names it in a
/// string, a config or task file names its module or runs one of its console scripts,
/// `pyproject.toml` has a `[tool.<name>]` table for it, or it registers a plugin entry point. A
/// distribution the venv lacks, or a project without a venv, stays silent. A package that a
/// package check of an installed library asks for, such as plotly for `pandas/missing-plotly`,
/// counts as used.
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
    let doc: toml_edit::Document<&str> =
        toml_edit::Document::parse(text.as_str()).context("cannot parse pyproject.toml")?;
    let declared = declared(&doc, &text);
    if declared.is_empty() {
        return Ok(Vec::new());
    }
    let project = pyproject.parent().unwrap_or(root);
    let evidence = Evidence::gather(project, &doc)?;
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
            let entry_points = installed.entry_points_of(&dep.name).unwrap_or_default();
            if importable.is_empty() || evidence.uses(&dep.name, &importable, &entry_points) {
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
                    "{} is declared in {} but nothing in the project imports, invokes, configures or names {}.",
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
fn declared(doc: &toml_edit::Document<&str>, text: &str) -> Vec<Declared> {
    let Some(project) = doc.get("project").and_then(toml_edit::Item::as_table_like) else {
        return Vec::new();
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
    let mut out = Vec::new();
    for (table, array) in arrays {
        for value in array {
            let Some(requirement) = value.as_str() else {
                continue;
            };
            let name = requirement_name(requirement);
            if name.is_empty() {
                continue;
            }
            let line = value
                .span()
                .map_or(1, |span| text[..span.start].matches('\n').count() + 1);
            out.push(Declared {
                name: name.to_owned(),
                table: table.clone(),
                line,
            });
        }
    }
    out
}

/// The distribution name at the front of a PEP 508 requirement, before extras, versions and
/// markers.
pub(crate) fn requirement_name(requirement: &str) -> &str {
    let end = requirement
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
        .unwrap_or(requirement.len());
    requirement[..end].trim()
}

/// Everything in a project that can show a distribution is used.
struct Evidence {
    /// Top-level module names: imports and dotted or bare module names written in Python
    /// strings or config and task files.
    modules: HashSet<String>,
    /// Whole Python strings and the words of config and task files, to match console scripts.
    words: HashSet<String>,
    /// The normalized `[tool.<name>]` table names of `pyproject.toml`.
    tool_tables: HashSet<String>,
}

impl Evidence {
    fn gather(project: &Path, doc: &toml_edit::Document<&str>) -> Result<Self> {
        let mut evidence = Self {
            modules: HashSet::new(),
            words: HashSet::new(),
            tool_tables: doc
                .get("tool")
                .and_then(toml_edit::Item::as_table_like)
                .map_or_else(HashSet::new, |tool| {
                    tool.iter().map(|(name, _)| normalized(name)).collect()
                }),
        };
        let python =
            crate::source::files_under(project, &[PathBuf::from(".")], crate::source::is_python)?;
        for file in python {
            if !matches!(classify_file_zone(&file), Zone::Production | Zone::Script) {
                continue;
            }
            if let Ok(text) = fs::read_to_string(project.join(&file)) {
                evidence.collect_python(&crate::syntax::parse(&text));
            }
        }
        let mut config = crate::source::files_under(project, &[PathBuf::from(".")], is_config)?;
        for hidden in [".github", ".gitea", ".mise", ".mise.toml", ".config/mise"] {
            if project.join(hidden).exists() {
                config.extend(crate::source::files_under(
                    project,
                    &[PathBuf::from(hidden)],
                    |_| true,
                )?);
            }
        }
        for file in config {
            if let Ok(text) = fs::read_to_string(project.join(&file)) {
                evidence.collect_words(&text);
            }
        }
        Ok(evidence)
    }

    fn collect_python(&mut self, root: &Root) {
        for node in root.root().dfs() {
            match &*node.kind() {
                "import_statement" => {
                    for name in node.field_children("name") {
                        let dotted = name.field("name").unwrap_or(name);
                        push_first(&dotted.text(), &mut self.modules);
                    }
                }
                "import_from_statement" => {
                    if let Some(module) = node.field("module_name")
                        && module.kind() == "dotted_name"
                    {
                        push_first(&module.text(), &mut self.modules);
                    }
                }
                "string_content" => {
                    let text = node.text();
                    if text.split('.').all(is_identifier) {
                        push_first(&text, &mut self.modules);
                    }
                    self.words.insert(text.trim().to_owned());
                }
                _ => {}
            }
        }
    }

    /// Splits a config or task file into words such as `cli-tool` and `yaml_plugin.storage`.
    fn collect_words(&mut self, text: &str) {
        for word in text
            .split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')))
            .map(|word| word.trim_end_matches('.'))
            .filter(|word| !word.is_empty())
        {
            if word.split('.').all(is_identifier) {
                push_first(word, &mut self.modules);
            }
            self.words.insert(word.to_owned());
        }
    }

    fn uses(&self, name: &str, importable: &[&String], entry_points: &EntryPoints) -> bool {
        entry_points.plugin
            || importable.iter().any(|m| self.modules.contains(m.as_str()))
            || entry_points.scripts.iter().any(|s| self.words.contains(s))
            || std::iter::once(name)
                .chain(importable.iter().map(|m| m.as_str()))
                .chain(entry_points.scripts.iter().map(String::as_str))
                .any(|table| self.tool_tables.contains(&normalized(table)))
    }
}

/// Config and task files outside hidden folders: TOML other than `pyproject.toml`, YAML, Pkl,
/// shell scripts, `Makefile`, `justfile` and the scripts in `mise-tasks/`.
fn is_config(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let extension = path.extension().and_then(|x| x.to_str()).unwrap_or("");
    name != "pyproject.toml"
        && (matches!(extension, "toml" | "yaml" | "yml" | "pkl" | "sh")
            || matches!(name, "Makefile" | "justfile" | "Justfile")
            || path.components().any(|c| c.as_os_str() == "mise-tasks"))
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

#[cfg(test)]
mod tests {
    use super::declared;

    #[test]
    fn declared_uses_array_item_span_lines() {
        let text = "\
[project]
name = \"httpx\"
keywords = [\"httpx\"]
dependencies = [
    \"httpx\",
    'rich>=13',
]

[project.optional-dependencies]
dev = [
    \"httpx\",
]
";
        let doc = toml_edit::Document::parse(text).expect("valid toml");
        let rows: Vec<(String, String, usize)> = declared(&doc, text)
            .into_iter()
            .map(|dep| (dep.name, dep.table, dep.line))
            .collect();
        assert_eq!(
            rows,
            vec![
                ("httpx".to_owned(), "[project].dependencies".to_owned(), 5),
                ("rich".to_owned(), "[project].dependencies".to_owned(), 6),
                (
                    "httpx".to_owned(),
                    "[project.optional-dependencies].dev".to_owned(),
                    11
                ),
            ]
        );
    }
}

#[cfg(test)]
#[path = "../tests/unit/unused_dependency.rs"]
mod unused_dependency_tests;
