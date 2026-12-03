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
        single_file_count: usize,
    ) -> Result<Report> {
        let count = crate::rewrite::workspace::apply(self, paths)?;
        self.check_report(
            self.scan_files(&self.collect_files(paths)?, None)?,
            single_file_count + count,
        )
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
