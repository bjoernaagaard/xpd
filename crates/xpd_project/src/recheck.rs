//! Check proposed file contents in the context of their project.

use std::path::Path;

use xpd_fix::{Finding, Recheck};
use xpd_python::{notebook::NotebookDocument, parses_python};
use xpd_wire::Severity;

use crate::discovery::{is_notebook, is_python};

/// The callback sees the proposed contents, including raw JSON for notebook files.
pub struct ProjectRecheck<F>(F);

impl<F: Fn(&Path, &str) -> Vec<Finding>> ProjectRecheck<F> {
    pub fn new(check: F) -> Self {
        Self(check)
    }
}

impl<F: Fn(&Path, &str) -> Vec<Finding>> Recheck for ProjectRecheck<F> {
    fn findings(&self, path: &Path, text: &str) -> Vec<Finding> {
        let valid = if is_notebook(path) {
            NotebookDocument::from_source_code(text).is_ok_and(|doc| doc.has_valid_syntax())
        } else if is_python(path)
            || path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("pyi"))
        {
            parses_python(text)
        } else {
            true
        };
        let mut findings = (self.0)(path, text);
        if !valid {
            findings.push(Finding {
                rule: "syntax-error".to_owned(),
                severity: Severity::Error,
                range: 0..text.len(),
            });
        }
        findings
    }
}
