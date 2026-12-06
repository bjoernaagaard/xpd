//! Workspace graph and library-default analyzers backing the `untangle` rule pack.

mod dependency_cycles;
mod go_graph;
mod go_symbols;
mod javascript_graph;
mod javascript_symbols;
pub(crate) mod lookalikes;
mod module_graph;
mod python_facts;
mod redundancy;
mod rust_graph;
mod symbol_reach;
pub(crate) mod zones;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use anyhow::Result;
use ast_grep_language::SupportLang;
use serde::{Deserialize, Serialize};

use crate::javascript;
use crate::ledger::gix_source::Listing;
use crate::ledger::{FindingPlace, Tree};
use crate::syntax;

/// Internal finding shape produced by workspace graph analyzers before rule mapping.
#[derive(Debug, Clone)]
pub(super) struct Finding {
    pub(super) kind: UntangleKind,
    #[expect(dead_code, reason = "retained for graph analyzer helper signatures")]
    pub(super) key: String,
    pub(super) places: Vec<FindingPlace>,
    pub(super) evidence: String,
    #[expect(dead_code, reason = "retained for graph analyzer helper signatures")]
    pub(super) weight: usize,
}

/// Finding kinds emitted internally by workspace graph modules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum UntangleKind {
    VolatileImport,
    ImportCycle,
    Unreferenced,
    TestOnlyHelper,
    ConstantParameter,
    OneCallerParameter,
    DefaultArgument,
    OrphanedModule,
    SingleUseModule,
}

/// Cached per-file syntax and graph facts for Stage B `xpd check` workspace rules.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct WorkspaceFileFacts {
    pub(crate) shown: String,
    pub(crate) tracked: Option<String>,
    pub(crate) absolute: PathBuf,
    python: Option<python_facts::ModuleFacts>,
    defaults: Option<redundancy::DefaultArgFacts>,
    javascript: Option<javascript_graph::Module>,
    go: Option<go_graph::GoFile>,
    rust: Option<rust_graph::RustModule>,
}

/// Extracts serializable workspace-rule facts from one source file without touching git history.
pub(crate) fn extract_workspace_file(
    shown: String,
    tracked: Option<String>,
    absolute: PathBuf,
    language: SupportLang,
    text: &str,
    tree: Tree<'_>,
    listing: &Listing,
) -> WorkspaceFileFacts {
    let root = syntax::parse_as(text, language);
    let python = (language == SupportLang::Python).then(|| {
        python_facts::extract_module_facts(
            &absolute,
            std::path::Path::new(&shown),
            &root,
            text,
            |candidate| listing.exists(candidate),
        )
    });
    let defaults =
        (language == SupportLang::Python).then(|| redundancy::extract_default_arg_facts(&root));
    let javascript = javascript::is_js_ts(language).then(|| {
        javascript_graph::Module::read(
            shown.clone(),
            tracked.clone(),
            absolute.clone(),
            text,
            &root,
        )
    });
    let go = (language == SupportLang::Go)
        .then(|| go_graph::GoFile::read(shown.clone(), tracked.clone(), &absolute, text, &root))
        .flatten();
    let rust = (language == SupportLang::Rust)
        .then(|| {
            rust_graph::read_rust_module(
                shown.clone(),
                absolute.clone(),
                text,
                &root,
                tree,
                listing,
            )
        })
        .flatten();
    WorkspaceFileFacts {
        shown,
        tracked,
        absolute,
        python,
        defaults,
        javascript,
        go,
        rust,
    }
}

/// One cross-file workspace diagnostic produced for `xpd check`.
#[derive(Debug, Clone)]
pub(crate) struct WorkspaceDiagnostic {
    pub(crate) rule: &'static str,
    pub(crate) places: Vec<(String, Option<usize>)>,
    pub(crate) message: String,
}

/// Whether workspace evaluation should include library `default-argument` checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DefaultArgsMode {
    Include,
    Skip,
}

/// Evaluates the surviving Stage B workspace rules (`unreferenced`, `import-cycle`,
/// `default-argument`, `orphaned-module`, `single-use-module`) from cached per-file facts.
pub(crate) fn evaluate_workspace_graph(
    files: Vec<WorkspaceFileFacts>,
    tree: Tree<'_>,
    listing: &Listing,
    defaults: DefaultArgsMode,
) -> Result<Vec<WorkspaceDiagnostic>> {
    let findings = collect_workspace_findings(files, tree, listing, defaults)?;
    Ok(findings
        .into_iter()
        .filter_map(|finding| {
            let rule = match finding.kind {
                UntangleKind::Unreferenced => "unreferenced",
                UntangleKind::ImportCycle => "import-cycle",
                UntangleKind::DefaultArgument => "default-argument",
                UntangleKind::OrphanedModule => "orphaned-module",
                UntangleKind::SingleUseModule => "single-use-module",
                _ => return None,
            };
            let places = finding
                .places
                .into_iter()
                .map(|place| (place.path, place.line))
                .collect();
            Some(WorkspaceDiagnostic {
                rule,
                places,
                message: finding.evidence,
            })
        })
        .collect())
}

fn collect_workspace_findings(
    files: Vec<WorkspaceFileFacts>,
    tree: Tree<'_>,
    listing: &Listing,
    defaults: DefaultArgsMode,
) -> Result<Vec<Finding>> {
    let empty_changes: HashMap<&str, Vec<usize>> = HashMap::new();
    let tracked: HashMap<String, String> = files
        .iter()
        .map(|file| {
            (
                file.shown.clone(),
                file.tracked.clone().unwrap_or_else(|| file.shown.clone()),
            )
        })
        .collect();

    let mut findings = Vec::new();
    if defaults == DefaultArgsMode::Include {
        let default_inputs: Vec<(&str, Option<&str>, &redundancy::DefaultArgFacts)> = files
            .iter()
            .filter_map(|file| {
                Some((
                    file.shown.as_str(),
                    file.tracked.as_deref(),
                    file.defaults.as_ref()?,
                ))
            })
            .collect();
        if !default_inputs.is_empty() {
            findings.extend(redundancy::default_arguments_from_facts(&default_inputs)?);
        }
    }

    let mut python_modules = Vec::new();
    let mut javascript = Vec::new();
    let mut go = Vec::new();
    let mut rust_modules = Vec::new();
    for file in files {
        if let Some(facts) = file.python {
            python_modules.push(python_facts::SurveyedModule {
                shown: file.shown.clone(),
                file: file.absolute,
                tracked: file.tracked.clone(),
                facts,
            });
        }
        if let Some(module) = file.javascript {
            javascript.push(module);
        }
        if let Some(go_file) = file.go {
            go.push(go_file);
        }
        if let Some(rust_mod) = file.rust {
            rust_modules.push(rust_mod);
        }
    }

    if !python_modules.is_empty() {
        let mut entry_points = zones::EntryPoints::registered_for(
            python_modules
                .iter()
                .map(|module| module.tracked.as_deref().unwrap_or(&module.shown)),
            |path| listing.repo_file(path),
        );
        let surveyed: HashSet<&str> = python_modules
            .iter()
            .map(|module| module.tracked.as_deref().unwrap_or(&module.shown))
            .collect();
        for (path, text) in listing.repo_texts(zones::names_code_from_outside) {
            if !surveyed.contains(path.as_str()) {
                entry_points.name_outside(&text);
            }
        }
        findings.extend(python_facts::cross_module_findings(
            &python_modules,
            &empty_changes,
            &entry_points,
        ));
    }
    if !javascript.is_empty() {
        let (_, js_findings) =
            javascript_graph::module_graph(&javascript, tree, listing, &empty_changes);
        findings.extend(js_findings);
    }
    if !go.is_empty() {
        let (_, go_findings) = go_graph::package_graph(&go, tree, listing, &empty_changes);
        findings.extend(go_findings);
    }
    if !rust_modules.is_empty() {
        let rust_graph = rust_graph::build_rust_graph_from_modules(rust_modules, listing);
        findings.extend(rust_graph::rust_findings(
            &rust_graph,
            &tracked,
            &empty_changes,
        ));
    }
    Ok(findings)
}
