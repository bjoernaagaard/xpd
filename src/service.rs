//! What xpd does for a project. The command line, the MCP server and the language server read
//! their own input, call this, and show the result in their own form.
//!
//! [`Session`] is one run. Its larger operations are methods in the modules they belong to:
//! [`Session::audit`] in `audit`, [`Session::map`] in `map`. [`DocumentCheck`] is the counterpart
//! for text that an editor holds and has not saved.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;

use crate::catalog::{Catalog, Filters, LocalRuleLanguages};
use crate::fix_plan::plan::{self, AnswerBundle, PlanBundle, PlanItem};
use crate::fix_plan::plan_apply::{self, ApplyPlanReport};
use crate::fix_safety::Applicability;
use crate::report::Report;
use crate::scan::{self, Found};
use crate::settings::Settings;
use crate::source::File;
use crate::style::Style;
use crate::venv::Venv;
use crate::workspace::{LoadedWorkspace, Workspace};

/// How a [`Session`] locates its Python virtual environment.
#[derive(Debug, Clone)]
pub(crate) enum SessionVenv {
    /// Discover the nearest `.venv` in or above `Session::root`, or `$VIRTUAL_ENV`.
    Auto,
    /// Reuse a pre-resolved environment (possibly `None`) anchored at `origin`, so temporary
    /// baseline checkouts evaluate against the same environment as the live repository.
    Fixed { venv: Option<Venv>, origin: PathBuf },
}

/// One run of xpd at `root`. Relative paths of an operation start at `root`.
#[derive(Debug)]
pub(crate) struct Session {
    pub(crate) root: PathBuf,
    /// The project file, or `None` for the one nearest to `root`.
    pub(crate) config: Option<PathBuf>,
    pub(crate) filters: Filters,
    pub(crate) venv: SessionVenv,
}

/// The issues of a run, and the workspace that found them.
#[derive(Debug)]
pub(crate) struct Checked {
    pub(crate) workspace: Workspace,
    pub(crate) report: Report,
}

impl Session {
    /// A run with every rule and the project file nearest to `root`.
    pub(crate) fn new(root: PathBuf) -> Self {
        Self::with_rules(root, None, Vec::new())
    }

    /// A run with explicit rule and severity filters and automatic venv discovery.
    pub(crate) fn with_filters(root: PathBuf, config: Option<PathBuf>, filters: Filters) -> Self {
        Self {
            root,
            config,
            filters,
            venv: SessionVenv::Auto,
        }
    }

    /// A run with the rules and packages that `rules` names, or with every rule when it is empty.
    pub(crate) fn with_rules(root: PathBuf, config: Option<PathBuf>, rules: Vec<String>) -> Self {
        Self::with_filters(
            root,
            config,
            Filters {
                rules,
                severity: None,
            },
        )
    }

    /// Pins this run to an already-resolved environment anchored at `origin`.
    pub(crate) fn with_venv(mut self, venv: Option<Venv>, origin: PathBuf) -> Self {
        self.venv = SessionVenv::Fixed { venv, origin };
        self
    }

    /// Reports the issues in `paths` and writes nothing but the cache.
    pub(crate) fn check(&self, paths: &[PathBuf]) -> Result<Checked> {
        let (workspace, scanned) = Workspace::scan_check(self, paths)?;
        let report = workspace.check_report(scanned)?;
        Ok(Checked { workspace, report })
    }

    /// Writes every fix up to `allowed`, then reports the issues that are left.
    pub(crate) fn fix(&self, paths: &[PathBuf], allowed: Applicability) -> Result<Checked> {
        let (workspace, scanned) = Workspace::scan_check_with_fix(self, paths, allowed)?;
        let report = workspace.fix_workspace(paths, scanned, allowed)?;
        Ok(Checked { workspace, report })
    }

    /// Asks in the terminal about each fix up to `allowed`, then reports the issues that are left.
    pub(crate) fn review(&self, paths: &[PathBuf], allowed: Applicability) -> Result<Checked> {
        let (workspace, scanned) = Workspace::scan_check_with_review(self, paths, allowed)?;
        let report = workspace.check_report(scanned)?;
        Ok(Checked { workspace, report })
    }

    /// The fixes in `paths` that need an answer before xpd can write them.
    pub(crate) fn plan(&self, paths: &[PathBuf]) -> Result<PlanBundle> {
        let (_, plans) = plan::collect_plans_with_workspace(self, paths)?;
        Ok(plans)
    }

    /// Writes the plans in `paths` that `answers` answers, all of them or none.
    pub(crate) fn apply_plan(
        &self,
        paths: &[PathBuf],
        answers: &AnswerBundle,
    ) -> Result<ApplyPlanReport> {
        let (workspace, plans) = plan::collect_plans_with_workspace(self, paths)?;
        plan_apply::apply_answers(&self.root, &workspace, &plans, answers)
    }

    /// The rules of the project, or only the rules that ship with xpd when `builtin` is set.
    pub(crate) fn catalog(&self, builtin: bool) -> Result<Catalog> {
        if builtin {
            return Catalog::embedded_filtered(None, Style::Default, &self.filters);
        }
        let settings = Settings::find(&self.root)?;
        Catalog::load_filtered(
            Catalog::config(&self.root, self.config.as_deref())?.as_deref(),
            None,
            settings.style,
            LocalRuleLanguages::All,
            &self.filters,
        )
    }
}

/// The issues of one document at one version of its text.
#[derive(Debug)]
pub(crate) struct DocumentCheck {
    pub(crate) workspace: Arc<Workspace>,
    pub(crate) analysis: scan::Linted,
}

impl DocumentCheck {
    /// Checks `text`, which the editor holds for the file at `path` below the project's folder and
    /// at `disk`. A rule file is also checked for errors that keep the project from loading.
    pub(crate) fn new(project: &LoadedWorkspace, path: &Path, disk: &Path, text: &str) -> Self {
        let workspace = Arc::clone(&project.workspace);
        let file = File {
            path,
            disk: Some(disk),
        };
        let mut analysis = workspace.analyze(file, text);
        if disk
            .extension()
            .is_some_and(|ext| ext == "yml" || ext == "yaml")
        {
            let error = workspace
                .catalog
                .validate_document(disk, text)
                .err()
                .map(|error| format!("{error:#}"))
                .or_else(|| project.error.clone());
            if let Some(message) = error {
                analysis
                    .found
                    .push(Found::invalid_rule(path.to_path_buf(), text, message));
            }
        }
        Self {
            workspace,
            analysis,
        }
    }

    /// The plans for the issues of the document that have no direct fix. `file` and `text` are the
    /// ones this check read.
    pub(crate) fn plans(&self, file: File<'_>, text: &str) -> Vec<PlanItem> {
        let has_plan = |found: &Found| found.fix.is_none() && found.fix_plan.is_some();
        if !self.analysis.found.iter().any(has_plan) {
            return Vec::new();
        }
        plan::extract_file_plans_with_calls(
            &self.workspace.root,
            file,
            text,
            &self.workspace.scan_cache(),
            &self.workspace.settings,
        )
        .0
    }
}
