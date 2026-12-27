//! Package checks: packages a library works better with, reported once per project when the
//! project's venv has the library but not the package.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
pub(crate) use xpd_project::package_check::{Calls, Seen, nearest_pyproject};
use xpd_project::package_check::{configured_tools, shown_path as shown};

use crate::catalog::Catalog;
use crate::pack::{PackageCheck, PackageCheckCondition};
use crate::report::Issue;
use crate::rule_id::RuleId;
use crate::severity::Severity;

use crate::venv::{Distributions, Venv};

/// The warning's message when the venv lacks the package and the project meets the
/// check's condition. `configured` holds the tools with a table in the project's
/// `pyproject.toml`, and `seen` holds what the run found of the check's `onlyWhere`.
fn report(
    check: &PackageCheck,
    installed: &Distributions,
    configured: &[&str],
    seen: Option<&Seen>,
    project: &Path,
) -> Option<String> {
    if installed.version(&check.package).is_some() {
        return None;
    }
    let uses =
        |tool: &String| configured.contains(&tool.as_str()) || installed.version(tool).is_some();
    let PackageCheckCondition {
        only_with,
        only_where,
    } = &check.when;
    if !only_with.is_empty() && !only_with.iter().any(uses) {
        return None;
    }
    match (only_where, seen) {
        (None, _) => Some(check.message.clone()),
        (Some(_), None) => None,
        (Some(_), Some(seen)) => Some(
            check
                .message
                .replace("{count}", &seen.count.to_string())
                .replace("{first}", &seen.first_in(project)),
        ),
    }
}

/// Every package check reports at this severity.
pub(crate) const SEVERITY: Severity = crate::pack::PACKAGE_CHECK_SEVERITY;

/// One warning for each package that a pack asks for and the venv lacks. A pack is checked only
/// when the venv has its library. `installed` is what `venv` holds, `project` is the folder the
/// run starts in, which is the working directory for the command line, and `calls` is what the
/// run found of the checks' `onlyWhere` shapes.
pub(crate) fn missing(
    catalog: &Catalog,
    venv: &Venv,
    installed: &Distributions,
    project: &Path,
    venv_origin: &Path,
    calls: &Calls,
) -> Result<Vec<Issue>> {
    let pyproject = nearest_pyproject(project)
        .map(|path| {
            let text = fs::read_to_string(&path)
                .with_context(|| format!("cannot read {}", path.display()))?;
            Ok::<_, anyhow::Error>((path, text))
        })
        .transpose()?;
    let configured = pyproject.as_ref().map(|(_, text)| configured_tools(text));
    let configured = configured.as_deref().unwrap_or_default();
    let file = match pyproject.as_ref() {
        Some((path, _)) => shown(path, project),
        None => shown(venv.root(), venv_origin),
    };
    Ok(catalog
        .packs
        .iter()
        .filter(|pack| !pack.package_checks.is_empty() && installed.version(&pack.module).is_some())
        .flat_map(|pack| {
            catalog
                .active_package_checks(pack)
                .map(move |check| (pack.as_ref(), check))
        })
        .filter_map(|(pack, check)| {
            let message = report(
                check,
                installed,
                configured,
                calls.get(&pack.module, &check.id),
                project,
            )?;
            Some(Issue {
                id: RuleId::qualified(&pack.module, &check.id),
                category: crate::category::RuleCategory::Default(pack.default_category),
                file: file.clone(),
                position: None,
                primary_span: None,
                severity: SEVERITY,
                message,
                fix: None,
                fix_plan: Some(crate::fix_spec::FixPlanKind::AddProjectDependency),
                help: pack.page(&check.id),
                related: Vec::new(),
                symbol: None,
            })
        })
        .collect())
}
