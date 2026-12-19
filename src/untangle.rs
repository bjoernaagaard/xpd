//! Workspace graph and library-default analyzers backing the `untangle` rule pack.

mod dependency_cycles;
mod facade_bypass;
mod forwarders;
mod go_graph;
mod go_symbols;
pub(crate) mod inline_expressions;
pub(crate) mod inline_helpers;
mod javascript_graph;
mod javascript_symbols;
mod module_graph;
mod package_cycles;
mod python_facts;
mod redundancy;
pub(crate) mod reexport;
mod rust_graph;
mod symbol_reach;
mod validators;

use std::collections::HashSet;
use std::path::PathBuf;

use anyhow::Result;
use ast_grep_language::SupportLang;
use serde::{Deserialize, Serialize};

use crate::javascript;
use crate::repo_tree::gix_source::Listing;
use crate::repo_tree::{FindingPlace, Tree};
use crate::syntax;

/// Internal finding shape produced by workspace graph analyzers before rule mapping.
#[derive(Debug, Clone)]
pub(super) struct Finding {
    pub(super) kind: UntangleKind,
    pub(super) places: Vec<FindingPlace>,
    pub(super) evidence: String,
    pub(super) symbol: Option<String>,
}

/// Finding kinds emitted internally by workspace graph modules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum UntangleKind {
    ImportCycle,
    PackageCycle,
    BypassedPackageFacade,
    Unreferenced,
    DefaultArgument,
    OrphanedModule,
    SingleUseModule,
    SingleUseWrapper,
    SingleUseHelper,
    DualSurfaceForwarder,
    DuplicateDefinition,
    InlineProjectHelper,
    InlineExportedExpression,
    PrivateImportReexport,
    IntraPackagePrivateImport,
    CollidingExport,
    UnreadInitParam,
    DottedSymbolAlias,
    ReexportCompatModule,
}

/// Whether `(callee_leaf, kw_name)` is exempt from `untangle/default-argument`.
pub(crate) fn is_explicit_default_kwarg(callee_leaf: &str, kw_name: &str) -> bool {
    redundancy::is_explicit_default_kwarg(callee_leaf, kw_name)
}

/// Recompute the definition facts that drive unreferenced diagnostics. No caller
/// graph can make a removed definition eligible again. Check all surviving names
/// in order, since a different definition may move onto the old line.
pub(crate) fn verify_definition_removal(before: &str, after: &str, line: usize) -> bool {
    let mut expected = python_facts::definitions(&crate::syntax::parse(before));
    let Some(index) = expected.iter().position(|def| def.line == line) else {
        return false;
    };
    expected.remove(index);
    let remaining = python_facts::definitions(&crate::syntax::parse(after));
    expected
        .iter()
        .map(|def| &def.name)
        .eq(remaining.iter().map(|def| &def.name))
}

/// Cached per-file syntax and graph facts for Stage B `xpd check` workspace rules.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct WorkspaceFileFacts {
    pub(crate) shown: String,
    pub(crate) tracked: Option<String>,
    pub(crate) absolute: PathBuf,
    python: Option<python_facts::ModuleFacts>,
    defaults: Option<redundancy::DefaultArgFacts>,
    #[serde(default)]
    lookalikes: Vec<crate::lookalikes::Definition>,
    #[serde(default)]
    helper_forms: inline_helpers::FileForms,
    #[serde(default)]
    expressions: inline_expressions::FileExpressions,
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
    extract_workspace_file_with_root(
        shown, tracked, absolute, language, text, None, tree, listing,
    )
}

/// Extracts workspace-rule facts from one source file, reusing `preparsed` when available.
#[expect(
    clippy::too_many_arguments,
    reason = "mirrors extract_workspace_file with an optional pre-parsed AST"
)]
pub(crate) fn extract_workspace_file_with_root(
    shown: String,
    tracked: Option<String>,
    absolute: PathBuf,
    language: SupportLang,
    text: &str,
    preparsed: Option<&crate::syntax::Root>,
    tree: Tree<'_>,
    listing: &Listing,
) -> WorkspaceFileFacts {
    let owned_root;
    let root = if let Some(existing) = preparsed {
        existing
    } else {
        owned_root = syntax::parse_as(text, language);
        &owned_root
    };
    let python = (language == SupportLang::Python).then(|| {
        python_facts::extract_module_facts(
            &absolute,
            std::path::Path::new(&shown),
            root,
            text,
            |candidate| listing.exists(candidate),
        )
    });
    let defaults = python.as_ref().map(|facts| {
        redundancy::extract_default_arg_facts(root, facts.module_name.as_deref(), &absolute)
    });
    let lookalikes = if language == SupportLang::Python {
        crate::lookalikes::definitions(&root.root())
    } else {
        Vec::new()
    };
    let helper_forms = if language == SupportLang::Python {
        inline_helpers::file_forms(&root.root())
    } else {
        inline_helpers::FileForms::default()
    };
    let expressions = if language == SupportLang::Python {
        inline_expressions::file_expressions(&root.root())
    } else {
        inline_expressions::FileExpressions::default()
    };
    let javascript = javascript::is_js_ts(language).then(|| {
        javascript_graph::Module::read(shown.clone(), tracked.clone(), absolute.clone(), text, root)
    });
    let go = (language == SupportLang::Go)
        .then(|| go_graph::GoFile::read(shown.clone(), tracked.clone(), &absolute, text, root))
        .flatten();
    let rust = (language == SupportLang::Rust)
        .then(|| {
            rust_graph::read_rust_module(shown.clone(), absolute.clone(), text, root, tree, listing)
        })
        .flatten();
    WorkspaceFileFacts {
        shown,
        tracked,
        absolute,
        python,
        defaults,
        lookalikes,
        helper_forms,
        expressions,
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
    pub(crate) symbol: Option<String>,
}

/// Whether workspace evaluation should include library `default-argument` checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DefaultArgsMode {
    Include,
    Skip,
}

/// Whether Stage B workspace evaluation covers the full project or only explicit files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkspaceScope {
    FilesOnly,
    FullProject,
}

/// Evaluates the surviving Stage B workspace rules (`unreferenced`, `import-cycle`,
/// `default-argument`, `orphaned-module`, `single-use-module`) from cached per-file facts.
pub(crate) fn evaluate_workspace_graph(
    files: Vec<WorkspaceFileFacts>,
    tree: Tree<'_>,
    listing: &Listing,
    defaults: DefaultArgsMode,
    untangle_settings: &crate::settings::UntangleSettings,
) -> Result<Vec<WorkspaceDiagnostic>> {
    let findings = collect_workspace_findings(files, tree, listing, defaults, untangle_settings)?;
    Ok(findings_to_diagnostics(findings))
}

/// Evaluates file-local `untangle/*` rules (`default-argument`, `duplicate-definition`) directly
/// over explicitly passed files, each as its shown path, its path on disk, its language and its
/// text, without building the repository graph. `default-argument` reads the function names of
/// the other Python files that `listing` surveys only when a call would otherwise pass a library
/// default.
pub(crate) fn evaluate_file_local(
    files: &[(String, PathBuf, SupportLang, &str)],
    listing: &Listing,
    defaults: DefaultArgsMode,
    untangle_settings: &crate::settings::UntangleSettings,
) -> Result<Vec<WorkspaceDiagnostic>> {
    let mut findings = Vec::new();
    let mut default_facts: Vec<(&str, &std::path::Path, redundancy::DefaultArgFacts)> = Vec::new();
    let mut lookalikes: Vec<(String, Vec<crate::lookalikes::Definition>)> = Vec::new();
    let mut helper_forms: Vec<(String, Option<String>, inline_helpers::FileForms)> = Vec::new();
    let mut expressions: Vec<(String, Option<String>, inline_expressions::FileExpressions)> =
        Vec::new();

    for (shown, absolute, language, text) in files {
        if *language != SupportLang::Python {
            continue;
        }
        let root = syntax::parse_as(text, *language);
        if defaults == DefaultArgsMode::Include {
            let path = std::path::Path::new(shown);
            let module = crate::imports::module_name(path, std::path::Path::is_file);
            default_facts.push((
                shown,
                absolute,
                redundancy::extract_default_arg_facts(&root, module.as_deref(), path),
            ));
        }
        if crate::zones::classify_file_zone(std::path::Path::new(shown))
            == crate::zones::Zone::Production
        {
            let defs = crate::lookalikes::definitions(&root.root());
            if !defs.is_empty() {
                lookalikes.push((shown.clone(), defs));
            }
            let path = std::path::Path::new(shown);
            let forms = inline_helpers::file_forms(&root.root());
            if !forms.is_empty() {
                let module = crate::imports::module_name(path, std::path::Path::is_file);
                helper_forms.push((shown.clone(), module, forms));
            }
            let found = inline_expressions::file_expressions(&root.root());
            if !found.is_empty() {
                let module = crate::imports::module_name(path, std::path::Path::is_file);
                expressions.push((shown.clone(), module, found));
            }
        }
    }

    if !default_facts.is_empty() {
        let default_inputs: Vec<(&str, &std::path::Path, &redundancy::DefaultArgFacts)> =
            default_facts
                .iter()
                .map(|(shown, absolute, facts)| (*shown, *absolute, facts))
                .collect();
        findings.extend(redundancy::default_arguments_from_facts(
            &default_inputs,
            listing,
        )?);
    }

    if !lookalikes.is_empty() {
        let clone_inputs: Vec<(&str, &[crate::lookalikes::Definition])> = lookalikes
            .iter()
            .map(|(shown, defs)| (shown.as_str(), defs.as_slice()))
            .collect();
        for clone in crate::lookalikes::workspace_duplicate_findings(
            &clone_inputs,
            &untangle_settings.allowed_duplicates,
        ) {
            findings.push(Finding {
                kind: UntangleKind::DuplicateDefinition,
                places: clone
                    .places
                    .into_iter()
                    .map(|(path, line)| FindingPlace::line(&path, line))
                    .collect(),
                evidence: clone.message,
                symbol: Some(clone.symbol),
            });
        }
    }

    let helper_inputs: Vec<(&str, Option<&str>, &inline_helpers::FileForms)> = helper_forms
        .iter()
        .map(|(shown, module, forms)| (shown.as_str(), module.as_deref(), forms))
        .collect();
    findings.extend(inline_copy_findings(
        &helper_inputs,
        &untangle_settings.preferred_helpers,
    ));

    let expression_inputs: Vec<(&str, Option<&str>, &inline_expressions::FileExpressions)> =
        expressions
            .iter()
            .map(|(shown, module, found)| (shown.as_str(), module.as_deref(), found))
            .collect();
    findings.extend(inline_expression_findings(
        &expression_inputs,
        &untangle_settings.allowed_duplicates,
    ));

    Ok(findings_to_diagnostics(findings))
}

/// `untangle/inline-exported-expression` findings over the expressions of production Python
/// files. An inline copy also names the formula's file, which its executable fix reads
/// (dynd/xpd#129); a pair names both functions and keeps the brief.
fn inline_expression_findings(
    files: &[(&str, Option<&str>, &inline_expressions::FileExpressions)],
    allowed_duplicates: &[crate::settings::AllowedDuplicate],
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
            let rule = match finding.kind {
                UntangleKind::Unreferenced => "unreferenced",
                UntangleKind::ImportCycle => "import-cycle",
                UntangleKind::PackageCycle => "package-cycle",
                UntangleKind::BypassedPackageFacade => "bypassed-package-facade",
                UntangleKind::DefaultArgument => "default-argument",
                UntangleKind::OrphanedModule => "orphaned-module",
                UntangleKind::SingleUseModule => "single-use-module",
                UntangleKind::SingleUseWrapper => "single-use-wrapper",
                UntangleKind::SingleUseHelper => "single-use-helper",
                UntangleKind::DualSurfaceForwarder => "dual-surface-forwarder",
                UntangleKind::DuplicateDefinition => "duplicate-definition",
                UntangleKind::InlineProjectHelper => "inline-project-helper",
                UntangleKind::InlineExportedExpression => "inline-exported-expression",
                UntangleKind::PrivateImportReexport => "private-import-reexport",
                UntangleKind::IntraPackagePrivateImport => "intra-package-private-import",
                UntangleKind::CollidingExport => "colliding-export",
                UntangleKind::UnreadInitParam => "unread-init-param",
                UntangleKind::DottedSymbolAlias => "dotted-symbol-alias",
                UntangleKind::ReexportCompatModule => "reexport-compat-module",
            };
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

fn collect_workspace_findings(
    files: Vec<WorkspaceFileFacts>,
    tree: Tree<'_>,
    listing: &Listing,
    defaults: DefaultArgsMode,
    untangle_settings: &crate::settings::UntangleSettings,
) -> Result<Vec<Finding>> {
    let mut findings = Vec::new();
    if defaults == DefaultArgsMode::Include {
        let default_inputs: Vec<(&str, &std::path::Path, &redundancy::DefaultArgFacts)> = files
            .iter()
            .filter_map(|file| {
                Some((
                    file.shown.as_str(),
                    file.absolute.as_path(),
                    file.defaults.as_ref()?,
                ))
            })
            .collect();
        if !default_inputs.is_empty() {
            findings.extend(redundancy::default_arguments_from_facts(
                &default_inputs,
                listing,
            )?);
        }
    }

    let clone_inputs: Vec<(&str, &[crate::lookalikes::Definition])> = files
        .iter()
        .filter(|file| {
            !file.lookalikes.is_empty()
                && file
                    .python
                    .as_ref()
                    .is_some_and(|py| py.zone == crate::zones::Zone::Production)
        })
        .map(|file| (file.shown.as_str(), file.lookalikes.as_slice()))
        .collect();
    if !clone_inputs.is_empty() {
        for clone in crate::lookalikes::workspace_duplicate_findings(
            &clone_inputs,
            &untangle_settings.allowed_duplicates,
        ) {
            findings.push(Finding {
                kind: UntangleKind::DuplicateDefinition,
                places: clone
                    .places
                    .into_iter()
                    .map(|(path, line)| FindingPlace::line(&path, line))
                    .collect(),
                evidence: clone.message,
                symbol: Some(clone.symbol),
            });
        }
    }

    let helper_inputs: Vec<(&str, Option<&str>, &inline_helpers::FileForms)> = files
        .iter()
        .filter_map(|file| {
            let py = file.python.as_ref()?;
            (py.zone == crate::zones::Zone::Production && !file.helper_forms.is_empty()).then_some(
                (
                    file.shown.as_str(),
                    py.module_name.as_deref(),
                    &file.helper_forms,
                ),
            )
        })
        .collect();
    findings.extend(inline_copy_findings(
        &helper_inputs,
        &untangle_settings.preferred_helpers,
    ));

    let expression_inputs: Vec<(&str, Option<&str>, &inline_expressions::FileExpressions)> = files
        .iter()
        .filter_map(|file| {
            let py = file.python.as_ref()?;
            (py.zone == crate::zones::Zone::Production && !file.expressions.is_empty()).then_some((
                file.shown.as_str(),
                py.module_name.as_deref(),
                &file.expressions,
            ))
        })
        .collect();
    findings.extend(inline_expression_findings(
        &expression_inputs,
        &untangle_settings.allowed_duplicates,
    ));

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
        let entry_points = python_entry_points(&python_modules, listing);
        findings.extend(python_facts::cross_module_findings(
            &python_modules,
            &entry_points,
        ));
    }
    if !javascript.is_empty() {
        let (_, js_findings) = javascript_graph::module_graph(&javascript, tree, listing);
        findings.extend(js_findings);
    }
    if !go.is_empty() {
        let (_, go_findings) = go_graph::package_graph(&go, tree, listing);
        findings.extend(go_findings);
    }
    if !rust_modules.is_empty() {
        let rust_graph = rust_graph::build_rust_graph_from_modules(rust_modules, listing);
        findings.extend(rust_graph::rust_findings(&rust_graph));
    }
    Ok(findings)
}

fn python_entry_points(
    python_modules: &[python_facts::SurveyedModule],
    listing: &Listing,
) -> crate::zones::EntryPoints {
    let mut entry_points = crate::zones::EntryPoints::registered_for(
        python_modules
            .iter()
            .map(|module| module.tracked.as_deref().unwrap_or(&module.shown)),
        |path| listing.repo_file(path),
    );
    let surveyed: HashSet<&str> = python_modules
        .iter()
        .map(|module| module.tracked.as_deref().unwrap_or(&module.shown))
        .collect();
    let outside_files = listing.repo_texts(crate::zones::names_code_from_outside);
    let outside_texts: Vec<&str> = outside_files
        .iter()
        .filter(|(path, _)| !surveyed.contains(path.as_str()))
        .map(|(_, text)| text.as_str())
        .collect();
    entry_points.name_outside_batch(&outside_texts);
    entry_points
}

/// Structural metadata for one mapped Python module.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub(crate) struct PythonMapFile {
    pub(crate) path: String,
    pub(crate) zone: &'static str,
    pub(crate) lines: usize,
    pub(crate) statements: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) doc: Option<String>,
    pub(crate) run: bool,
    pub(crate) facade: bool,
    pub(crate) imports: Vec<String>,
    pub(crate) importers: Vec<String>,
}

/// Snapshot of Python modules, resolved import edges, and untangle cleanup leads for `xpd map`.
#[derive(Debug, Clone)]
pub(crate) struct PythonMapSnapshot {
    pub(crate) files: Vec<PythonMapFile>,
    pub(crate) orphaned: Vec<String>,
    pub(crate) single_use: Vec<String>,
    pub(crate) cycles: Vec<Vec<String>>,
    pub(crate) duplicates: Vec<String>,
}

/// Builds a deterministic structural map and lead summary from extracted workspace file facts.
pub(crate) fn python_map_snapshot(
    files: Vec<WorkspaceFileFacts>,
    listing: &Listing,
) -> PythonMapSnapshot {
    let duplicates = duplicate_clone_messages(&files);
    let mut python_modules: Vec<python_facts::SurveyedModule> = files
        .into_iter()
        .filter_map(|file| {
            let facts = file.python?;
            Some(python_facts::SurveyedModule {
                shown: file.shown,
                file: file.absolute,
                tracked: file.tracked,
                facts,
            })
        })
        .collect();
    python_modules.sort_by(|a, b| a.shown.cmp(&b.shown));

    let entry_points = python_entry_points(&python_modules, listing);
    let graph = module_graph::ModuleImportGraph::new(&python_modules);
    let project = symbol_reach::ProjectSymbolIndex::new(&python_modules);
    let mapped = collect_mapped_files(&python_modules, &graph);

    let mut orphaned: Vec<String> = graph
        .orphaned(&entry_points, &project)
        .into_iter()
        .filter_map(|finding| finding.places.into_iter().next().map(|place| place.path))
        .collect();
    orphaned.sort();

    let mut single_use: Vec<String> = graph
        .single_use(&entry_points)
        .into_iter()
        .filter_map(|finding| finding.places.into_iter().next().map(|place| place.path))
        .collect();
    single_use.sort();

    let mut cycles: Vec<Vec<String>> = graph
        .cycle_groups()
        .into_iter()
        .map(|group| {
            let mut paths: Vec<String> = group
                .into_iter()
                .map(|idx| python_modules[idx].shown.clone())
                .collect();
            paths.sort();
            paths
        })
        .collect();
    cycles.sort();

    PythonMapSnapshot {
        files: mapped,
        orphaned,
        single_use,
        cycles,
        duplicates,
    }
}

fn duplicate_clone_messages(files: &[WorkspaceFileFacts]) -> Vec<String> {
    let clone_refs: Vec<(&str, &[crate::lookalikes::Definition])> = files
        .iter()
        .filter(|file| {
            !file.lookalikes.is_empty()
                && file
                    .python
                    .as_ref()
                    .is_some_and(|py| py.zone == crate::zones::Zone::Production)
        })
        .map(|file| (file.shown.as_str(), file.lookalikes.as_slice()))
        .collect();
    crate::lookalikes::workspace_duplicate_findings(&clone_refs, &[])
        .into_iter()
        .map(|clone| clone.message)
        .collect()
}

fn collect_mapped_files(
    python_modules: &[python_facts::SurveyedModule],
    graph: &module_graph::ModuleImportGraph<'_>,
) -> Vec<PythonMapFile> {
    let mut mapped = Vec::with_capacity(python_modules.len());
    for (nth, module) in python_modules.iter().enumerate() {
        let mut imports: Vec<String> = graph
            .imported_indices(nth)
            .into_iter()
            .map(|idx| python_modules[idx].shown.clone())
            .collect();
        imports.sort();
        let mut importers: Vec<String> = graph
            .importer_indices(nth)
            .iter()
            .map(|&idx| python_modules[idx].shown.clone())
            .collect();
        importers.sort();
        mapped.push(PythonMapFile {
            path: module.shown.clone(),
            zone: module.facts.zone.as_str(),
            lines: module.facts.loc,
            statements: module.facts.statements,
            doc: module.facts.doc.clone(),
            run: module.facts.has_main_guard,
            facade: module.facts.is_facade,
            imports,
            importers,
        });
    }
    mapped
}
