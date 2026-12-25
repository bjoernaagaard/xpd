//! The part of a run after the file scan: workspace fixes, and the checks of the project itself.

use std::path::PathBuf;

use anyhow::Result;

use crate::catalog;
use crate::fix_safety::Applicability;
use crate::report::Report;
use crate::workspace::Workspace;

impl Workspace {
    pub(crate) fn fix_workspace(
        &self,
        paths: &[PathBuf],
        mut scanned: crate::scan::Scanned,
        allowed: Applicability,
    ) -> Result<Report> {
        let mut total_fixed = scanned.fixed;
        for _ in 0..4 {
            let has_python_ws_issue = allowed >= Applicability::Unsafe
                && scanned.issues.iter().any(|issue| {
                    crate::fix_spec::is_python_workspace_fix_rule(
                        issue.id.package(),
                        issue.id.name(),
                    )
                });
            let has_untangle_ws_issue = scanned.issues.iter().any(|issue| {
                issue.id.package() == "untangle" && issue.fix.is_some_and(|level| level <= allowed)
            });
            if !has_python_ws_issue && !has_untangle_ws_issue {
                break;
            }
            let count = crate::fix_plan::workspace::apply(self, paths, allowed)?;
            if count == 0 {
                break;
            }
            total_fixed += count;
            let files = self.collect_files(paths)?;
            let rescanned = self.scan_files(&files, Some(allowed))?;
            let sf_fixed = rescanned.fixed;
            total_fixed += sf_fixed;
            scanned = crate::workspace::attach_workspace_rules(
                &self.root,
                paths,
                &self.catalog,
                &self.settings,
                &files,
                None,
                rescanned,
            )?;
            if sf_fixed == 0 {
                break;
            }
        }
        scanned.fixed = total_fixed;
        self.check_report(scanned)
    }

    pub(crate) fn check_report(&self, scanned: crate::scan::Scanned) -> Result<Report> {
        let mut issues = scanned.issues;
        issues.extend(self.package_issues(&scanned.calls)?);
        issues.extend(self.dependency_issues()?);
        for path in &scanned.pass_limit {
            eprintln!(
                "xpd: {}: stopped fixing after reaching the pass limit; some fixable issues may remain",
                path.display()
            );
        }
        for warning in self
            .catalog
            .project
            .iter()
            .flat_map(catalog::LocalProject::warnings)
        {
            eprintln!("xpd: {warning}");
        }
        Ok(Report {
            issues,
            fixed: scanned.fixed,
            skipped: scanned.skipped,
        })
    }
}
