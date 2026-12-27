//! `untangle/unused-dependency`: distributions a project declares and nothing in it imports,
//! invokes, configures or names, read from the venv's `.dist-info` metadata without starting
//! Python.

use crate::catalog::Catalog;
use crate::fix_spec::FixPlanKind;
use crate::report::{Issue, Position};
use crate::venv::{Distributions, normalized};
use anyhow::Result;
use std::collections::HashSet;
use std::path::Path;
use xpd_project::dependency_use::find_unused_dependencies;
pub(crate) use xpd_project::dependency_use::requirement_name;

/// The rule name inside the `untangle` pack.
const RULE: &str = "unused-dependency";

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
    let required = required_by_package_checks(installed);
    Ok(find_unused_dependencies(installed, root, &required)?
        .into_iter()
        .map(|unused| Issue {
            id: rule.id.clone(),
            category: pack.rule_category(),
            message: unused.message(),
            file: unused.file,
            position: Some(Position {
                line: unused.declaration.line,
                column: 1,
            }),
            primary_span: None,
            severity: rule.severity_under(catalog.style),
            fix: None,
            fix_plan: Some(FixPlanKind::RemoveProjectDependency),
            help: pack.page(RULE),
            related: Vec::new(),
            symbol: Some(unused.declaration.name),
        })
        .collect())
}

/// The normalized names of the packages that a package check of an installed library asks the
/// project to have, whether or not `--rule` selects that check.
fn required_by_package_checks(installed: &Distributions) -> HashSet<String> {
    crate::pack::package_check_packages(installed)
        .iter()
        .map(|package| normalized(package))
        .collect()
}

#[cfg(test)]
mod tests {
    use xpd_project::dependency_use::declared_dependencies as declared;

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
