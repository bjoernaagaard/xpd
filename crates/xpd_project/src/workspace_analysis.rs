//! Workspace analysis for the `untangle` pack.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::Result;
use xpd_graph::{
    FindingKind as UntangleKind, FindingPlace, GraphFinding as Finding, LanguageBackend,
    PythonBackend, Zone, classify_file_zone,
};
use xpd_lang_treesitter::JavaScriptBackend;
use xpd_python::SyntaxView;
use xpd_rules::lookalikes;
pub use xpd_rules::workspace::fixes::verify_definition_removal;
use xpd_rules::workspace::{default_args, inline_expressions, inline_helpers, validators};

use crate::discovery::Listing;
use crate::git_tree::Tree;
use crate::graph::{
    ExtractedFileFacts, evaluate_listed_graph, extract_file_facts, python_file_facts_from_view,
};
use crate::native_symbols;
use crate::python_modules::module_name;
use crate::redundancy::{self, DefaultArgIndex};

/// The project settings that change what the workspace analysis reports.
#[derive(Debug, Clone, Copy, Default)]
pub struct WorkspaceAnalysisOptions<'a> {
    /// The names of each group of definitions that may look alike.
    pub allowed_duplicates: &'a [&'a BTreeSet<String>],
    /// Dotted `module.function` validators that `untangle/inline-project-helper` matches by
    /// their raise guards.
    pub preferred_helpers: &'a [String],
}

/// What one file adds to the workspace analysis. Python imports are resolved only when
/// evaluating a complete snapshot.
#[derive(Debug, Clone)]
pub struct WorkspaceFileFacts {
    shown: String,
    absolute: PathBuf,
    graph: Option<ExtractedFileFacts>,
    defaults: Option<default_args::DefaultArgFacts>,
    lookalikes: Vec<lookalikes::Definition>,
    helper_forms: inline_helpers::FileForms,
    expressions: inline_expressions::FileExpressions,
}

impl WorkspaceFileFacts {
    fn local(
        shown: String,
        absolute: PathBuf,
        is_python: bool,
        text: &str,
        listing: &Listing,
    ) -> (Self, Option<SyntaxView>) {
        let mut file = Self {
            shown,
            absolute,
            graph: None,
            defaults: None,
            lookalikes: Vec::new(),
            helper_forms: inline_helpers::FileForms::default(),
            expressions: inline_expressions::FileExpressions::default(),
        };
        let mut view = None;
        if is_python {
            let parsed = SyntaxView::parse(text);
            let root = parsed.root(text);
            let module = module_name(&file.absolute, |path| listing.exists(path));
            file.defaults = Some(default_args::extract_default_arg_facts(
                root,
                module.as_deref(),
                &file.absolute,
            ));
            if classify_file_zone(Path::new(&file.shown)) == Zone::Production {
                file.lookalikes = lookalikes::definitions(root);
                file.helper_forms = inline_helpers::file_forms(root);
                file.expressions = inline_expressions::file_expressions(root);
            }
            view = Some(parsed);
        }
        (file, view)
    }
}

/// Reads the facts of one file. `is_python` also holds for a Python file that its name does not
/// show, such as a script without an extension. `text` is the source that the file-local checks
/// read, and `notebook_json` is the whole document of a notebook.
pub fn extract_workspace_file(
    shown: String,
    absolute: PathBuf,
    is_python: bool,
    text: &str,
    notebook_json: Option<&str>,
    tree: Tree<'_>,
    listing: &Listing,
) -> WorkspaceFileFacts {
    let (mut file, view) = WorkspaceFileFacts::local(shown, absolute, is_python, text, listing);
    let tracked = tree.tracked(&file.absolute);
    file.graph = if notebook_json.is_none()
        && !crate::discovery::is_notebook(&file.absolute)
        && PythonBackend.supports_path(&file.absolute)
        && let Some(view) = view.as_ref()
    {
        Some(python_file_facts_from_view(
            &file.shown,
            tracked.as_deref(),
            &file.absolute,
            text,
            view,
        ))
    } else {
        extract_file_facts(
            &file.shown,
            tracked.as_deref(),
            &file.absolute,
            notebook_json.unwrap_or(text),
            tree.top.or(tree.shown_from),
            &|path| listing.exists(path),
            &|path| std::fs::read_to_string(path).ok(),
        )
    };
    file
}

/// One cross-file workspace diagnostic produced for `xpd check`.
#[derive(Debug, Clone)]
pub struct WorkspaceDiagnostic {
    pub rule: &'static str,
    pub places: Vec<(String, Option<usize>)>,
    pub message: String,
    pub symbol: Option<String>,
}

/// Whether workspace evaluation should include library `default-argument` checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultArgsMode {
    Include,
    Skip,
}

/// Whether Stage B workspace evaluation covers the full project or only explicit files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceScope {
    FilesOnly,
    FullProject,
}

/// The findings of the complete snapshot `files`.
pub fn evaluate_workspace_graph(
    files: Vec<WorkspaceFileFacts>,
    tree: Tree<'_>,
    listing: &Listing,
    defaults: DefaultArgsMode,
    options: WorkspaceAnalysisOptions<'_>,
    index: &mut dyn DefaultArgIndex,
) -> Result<Vec<WorkspaceDiagnostic>> {
    let mut findings = local_findings(&files, listing, defaults, options, index)?;
    let extracted: Vec<_> = files.into_iter().filter_map(|file| file.graph).collect();
    findings.extend(evaluate_listed_graph(
        &extracted,
        tree.top.or(tree.shown_from),
        listing,
    ));
    findings.retain(|finding| {
        finding.kind != UntangleKind::Unreferenced
            || finding
                .places
                .first()
                .is_none_or(|place| !JavaScriptBackend.supports_path(Path::new(&place.path)))
    });
    findings.extend(native_symbols::findings(
        &extracted,
        tree.top.or(tree.shown_from),
        listing,
    ));
    Ok(findings_to_diagnostics(findings))
}

/// The findings that need no import graph, over Python `files`: each as its shown path, its path
/// on disk and its source.
pub fn evaluate_file_local(
    files: &[(String, PathBuf, &str)],
    listing: &Listing,
    defaults: DefaultArgsMode,
    options: WorkspaceAnalysisOptions<'_>,
    index: &mut dyn DefaultArgIndex,
) -> Result<Vec<WorkspaceDiagnostic>> {
    let files: Vec<_> = files
        .iter()
        .map(|(shown, absolute, text)| {
            WorkspaceFileFacts::local(shown.clone(), absolute.clone(), true, text, listing).0
        })
        .collect();
    Ok(findings_to_diagnostics(local_findings(
        &files, listing, defaults, options, index,
    )?))
}

fn local_findings(
    files: &[WorkspaceFileFacts],
    listing: &Listing,
    defaults: DefaultArgsMode,
    options: WorkspaceAnalysisOptions<'_>,
    index: &mut dyn DefaultArgIndex,
) -> Result<Vec<Finding>> {
    let mut findings = Vec::new();
    if defaults == DefaultArgsMode::Include {
        let inputs: Vec<_> = files
            .iter()
            .filter_map(|file| {
                Some((
                    file.shown.as_str(),
                    file.absolute.as_path(),
                    file.defaults.as_ref()?,
                ))
            })
            .collect();
        findings.extend(redundancy::default_arguments_from_facts(
            &inputs, listing, index,
        )?);
    }
    let definitions: Vec<_> = files
        .iter()
        .filter(|file| !file.lookalikes.is_empty())
        .map(|file| (file.shown.as_str(), file.lookalikes.as_slice()))
        .collect();
    findings.extend(duplicate_definition_findings(
        &definitions,
        options.allowed_duplicates,
    ));
    let modules: Vec<_> = files
        .iter()
        .filter(|file| !file.helper_forms.is_empty() || !file.expressions.is_empty())
        .map(|file| {
            (
                file,
                module_name(&file.absolute, |path| listing.exists(path)),
            )
        })
        .collect();
    let helpers: Vec<_> = modules
        .iter()
        .filter(|(file, _)| !file.helper_forms.is_empty())
        .map(|(file, module)| (file.shown.as_str(), module.as_deref(), &file.helper_forms))
        .collect();
    findings.extend(inline_copy_findings(&helpers, options.preferred_helpers));
    let expressions: Vec<_> = modules
        .iter()
        .filter(|(file, _)| !file.expressions.is_empty())
        .map(|(file, module)| (file.shown.as_str(), module.as_deref(), &file.expressions))
        .collect();
    findings.extend(inline_expression_findings(
        &expressions,
        options.allowed_duplicates,
    ));
    Ok(findings)
}

/// `untangle/inline-exported-expression` findings over the expressions of production Python
/// files. An inline copy also names the formula's file, which its executable fix reads
/// (dynd/xpd#129); a pair names both functions and keeps the brief.
fn inline_expression_findings(
    files: &[(&str, Option<&str>, &inline_expressions::FileExpressions)],
    allowed_duplicates: &[&BTreeSet<String>],
) -> Vec<Finding> {
    inline_expressions::inline_expressions(files, allowed_duplicates)
        .into_iter()
        .map(|found| Finding {
            kind: UntangleKind::InlineExportedExpression,
            places: found
                .places
                .iter()
                .map(|(path, line)| FindingPlace::line(path, *line))
                .chain(found.formula_path.as_deref().map(FindingPlace::file))
                .collect(),
            evidence: found.message,
            symbol: Some(found.formula),
        })
        .collect()
}

/// `untangle/inline-project-helper` findings over the forms of production Python files: inline
/// copies of one-`return` predicates, and functions that repeat the guards of a
/// `preferred-helpers` validator. A predicate copy also names the helper's file, which its
/// executable fix reads (dynd/xpd#124); validator copies carry only the site and keep the brief.
fn inline_copy_findings(
    files: &[(&str, Option<&str>, &inline_helpers::FileForms)],
    preferred: &[String],
) -> Vec<Finding> {
    let validator_inputs: Vec<(&str, Option<&str>, &[validators::Validator])> = files
        .iter()
        .map(|&(path, module, forms)| (path, module, forms.validators.as_slice()))
        .collect();
    let copies = inline_helpers::inline_copies(files)
        .into_iter()
        .map(|copy| {
            (
                copy.path,
                copy.line,
                copy.message,
                copy.helper,
                Some(copy.helper_path),
            )
        });
    let validator_copies = validators::validator_copies(&validator_inputs, preferred)
        .into_iter()
        .map(|copy| (copy.path, copy.line, copy.message, copy.helper, None));
    copies
        .chain(validator_copies)
        .map(|(path, line, message, helper, helper_path)| Finding {
            kind: UntangleKind::InlineProjectHelper,
            places: std::iter::once(FindingPlace::line(&path, line))
                .chain(helper_path.as_deref().map(FindingPlace::file))
                .collect(),
            evidence: message,
            symbol: Some(helper),
        })
        .collect()
}

fn findings_to_diagnostics(findings: Vec<Finding>) -> Vec<WorkspaceDiagnostic> {
    findings
        .into_iter()
        .map(|finding| {
            let rule = finding.kind.rule_name();
            let places = finding
                .places
                .into_iter()
                .map(|place| (place.path, place.line))
                .collect();
            WorkspaceDiagnostic {
                rule,
                places,
                message: finding.evidence,
                symbol: finding.symbol,
            }
        })
        .collect()
}

fn duplicate_definition_findings(
    clone_inputs: &[(&str, &[lookalikes::Definition])],
    allowed_duplicates: &[&BTreeSet<String>],
) -> Vec<Finding> {
    lookalikes::workspace_duplicate_findings(clone_inputs, allowed_duplicates)
        .into_iter()
        .map(|clone| Finding {
            kind: UntangleKind::DuplicateDefinition,
            places: clone
                .places
                .into_iter()
                .map(|(path, line)| FindingPlace::line(&path, line))
                .collect(),
            evidence: clone.message,
            symbol: Some(clone.symbol),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use xpd_graph::{ModuleGraphFacts, ModuleImportGraph, from_python_facts};
    use xpd_python::module_facts::extract_module_facts;

    fn surveyed(entries: &[(&str, &str)]) -> Vec<ModuleGraphFacts> {
        let paths: Vec<PathBuf> = entries
            .iter()
            .map(|(name, _)| PathBuf::from(format!("/proj/{name}")))
            .collect();
        entries
            .iter()
            .zip(&paths)
            .map(|((name, text), file)| {
                from_python_facts(
                    extract_module_facts(text),
                    name,
                    Some(name),
                    file,
                    &|candidate| paths.iter().any(|p| p == candidate),
                )
            })
            .collect()
    }

    #[test]
    fn cycle_groups_preserve_tarjan_order_and_respect_type_checking_polarity() {
        let ordered = surveyed(&[
            ("a.py", "import b\n"),
            ("b.py", "import a\n"),
            ("c.py", "import d\n"),
            ("d.py", "import c\n"),
        ]);
        let graph = ModuleImportGraph::new(&ordered);
        assert_eq!(graph.cycle_groups(), vec![vec![0, 1], vec![2, 3]]);

        let guarded_positive = surveyed(&[
            (
                "a.py",
                "from typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    from b import y\nx = 1\n",
            ),
            ("b.py", "from a import x\ny = x\n"),
        ]);
        assert!(
            ModuleImportGraph::new(&guarded_positive)
                .cycles()
                .is_empty()
        );

        let guarded_negative = surveyed(&[
            (
                "a.py",
                "from typing import TYPE_CHECKING\nif not TYPE_CHECKING:\n    from b import y\nx = 1\n",
            ),
            ("b.py", "from a import x\ny = x\n"),
        ]);
        let findings = ModuleImportGraph::new(&guarded_negative).cycles();
        assert_eq!(findings.len(), 1);
        let places: Vec<(&str, Option<usize>)> = findings[0]
            .places
            .iter()
            .map(|place| (place.path.as_str(), place.line))
            .collect();
        assert_eq!(places, vec![("a.py", Some(3)), ("b.py", Some(1))]);
    }
}
