//! Top-level `xpd check` orchestration across single-file fixes, workspace rewrites, and review.

use std::path::PathBuf;

use anyhow::Result;

use crate::catalog;
use crate::fix_safety::Applicability;
use crate::report::Report;
use crate::workspace::Workspace;

/// Whether a lint run writes fixes, and up to which level.
#[derive(Debug, Clone, Copy)]
pub(crate) enum FixMode {
    Apply(Option<Applicability>),
    Review(Applicability),
}

impl Workspace {
    pub(crate) fn fix_workspace(
        &self,
        paths: &[PathBuf],
        mut scanned: crate::scan::Scanned,
        allowed: Applicability,
    ) -> Result<Report> {
        let mut total_fixed = scanned.fixed;
        let has_dir = paths.iter().any(|p| self.root.join(p).is_dir());
        for _ in 0..4 {
            let has_python_ws_issue = allowed >= Applicability::Unsafe
                && scanned.issues.iter().any(|issue| {
                    crate::fix_spec::is_python_workspace_fix_rule(
                        issue.id.package(),
                        issue.id.name(),
                    )
                });
            let has_untangle_ws_issue = has_dir
                && scanned.issues.iter().any(|issue| {
                    issue.id.package() == "untangle"
                        && issue.fix.is_some_and(|level| level <= allowed)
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
                &files,
                None,
                rescanned,
            )?;
            if sf_fixed == 0 {
                break;
            }
        }
        self.check_report(scanned, total_fixed)
    }

    pub(crate) fn check_report(
        &self,
        scanned: crate::scan::Scanned,
        fixed: usize,
    ) -> Result<Report> {
        let mut issues = scanned.issues;
        issues.extend(self.package_issues(&scanned.calls)?);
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
            fixed,
            skipped: scanned.skipped,
        })
    }
}
