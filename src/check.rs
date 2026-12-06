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
        scanned: crate::scan::Scanned,
        allowed: Applicability,
    ) -> Result<Report> {
        let single_file_count = scanned.fixed;
        let has_dir = paths.iter().any(|p| self.root.join(p).is_dir());
        let has_python_ws_issue = allowed >= Applicability::Unsafe
            && scanned.issues.iter().any(|issue| {
                issue.id.package() == "python"
                    && matches!(
                        issue.id.name(),
                        "import-alias"
                            | "module-private-name"
                            | "pass-through-function"
                            | "symbol-alias"
                            | "wildcard-import"
                    )
            });
        let has_untangle_ws_issue = has_dir
            && scanned.issues.iter().any(|issue| {
                issue.id.package() == "untangle" && issue.fix.is_some_and(|level| level <= allowed)
            });
        if !has_python_ws_issue && !has_untangle_ws_issue {
            return self.check_report(scanned, single_file_count);
        }
        let count = crate::rewrite::workspace::apply(self, paths, allowed)?;
        if count == 0 {
            return self.check_report(scanned, single_file_count);
        }
        let files = self.collect_files(paths)?;
        let rescanned = self.scan_files(&files, None)?;
        let rescanned = crate::workspace::attach_workspace_rules(
            &self.root,
            paths,
            &self.catalog,
            &files,
            None,
            rescanned,
        )?;
        self.check_report(rescanned, single_file_count + count)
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
