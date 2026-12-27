//! Per-file extraction and workspace-wide resolution against a single live snapshot.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use xpd_graph::{
    EntryPoints, ExtractContext, GraphFinding, GraphLanguage, LanguageBackend, MapSnapshot,
    ModuleGraphFacts, PythonBackend, Zone, analyze_modules, build_map_snapshot, classify_file_zone,
    from_python_facts, names_code_from_outside,
};
use xpd_lang_treesitter::{
    GoBackend, GoWorkspaceModule, JavaScriptBackend, RustBackend, RustWorkspaceModule,
    analyze_go_workspace, backend_for_path, resolve_rust_workspace,
};
use xpd_python::SyntaxView;
use xpd_python::module_facts::{
    ImportScope, PythonModuleFacts, extract_module_facts_with_view, extract_notebook_module_facts,
};

use crate::discovery::{Listing, is_notebook};

/// Python keeps raw AST facts and resolves imports on each live snapshot. Other languages keep
/// their source text so resolution follows live workspace files and config manifests.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ExtractedFileFacts {
    Python {
        shown: String,
        tracked: Option<String>,
        absolute: PathBuf,
        facts: Box<PythonModuleFacts>,
    },
    Source {
        language: GraphLanguage,
        shown: String,
        tracked: Option<String>,
        absolute: PathBuf,
        text: String,
    },
}

pub(crate) fn python_file_facts(
    shown: &str,
    tracked: Option<&str>,
    absolute: &Path,
    text: &str,
) -> Option<ExtractedFileFacts> {
    if is_notebook(absolute) {
        let facts = extract_notebook_module_facts(text).ok()?;
        return Some(python_facts(shown, tracked, absolute, facts));
    }
    Some(python_file_facts_from_view(
        shown,
        tracked,
        absolute,
        text,
        &SyntaxView::parse(text),
    ))
}

/// Extracts a plain Python file using the same syntax view as its local workspace checks.
/// Notebooks use cell-aware extraction through [`extract_file_facts`].
pub fn python_file_facts_from_view(
    shown: &str,
    tracked: Option<&str>,
    absolute: &Path,
    text: &str,
    view: &SyntaxView,
) -> ExtractedFileFacts {
    python_facts(
        shown,
        tracked,
        absolute,
        extract_module_facts_with_view(text, view),
    )
}

fn python_facts(
    shown: &str,
    tracked: Option<&str>,
    absolute: &Path,
    facts: PythonModuleFacts,
) -> ExtractedFileFacts {
    ExtractedFileFacts::Python {
        shown: shown.to_owned(),
        tracked: tracked.map(str::to_owned),
        absolute: absolute.to_owned(),
        facts: Box::new(facts),
    }
}

/// Extracts facts without resolving cross-file imports. Unknown extensions and invalid notebook
/// documents yield no facts.
pub fn extract_file_facts(
    shown: &str,
    tracked: Option<&str>,
    absolute: &Path,
    text: &str,
    _workspace_root: Option<&Path>,
    _path_exists: &dyn Fn(&Path) -> bool,
    _read_file: &dyn Fn(&Path) -> Option<String>,
) -> Option<ExtractedFileFacts> {
    if PythonBackend.supports_path(absolute) {
        return python_file_facts(shown, tracked, absolute, text);
    }
    let backend = backend_for_path(absolute)?;
    Some(ExtractedFileFacts::Source {
        language: backend.language(),
        shown: shown.to_owned(),
        tracked: tracked.map(str::to_owned),
        absolute: absolute.to_owned(),
        text: text.to_owned(),
    })
}

/// The Python modules in the current snapshot, with fresh import targets.
pub fn resolve_python_modules(
    files: &[ExtractedFileFacts],
    path_exists: &(dyn Fn(&Path) -> bool + Sync),
) -> Vec<ModuleGraphFacts> {
    files
        .par_iter()
        .filter_map(|file| {
            let ExtractedFileFacts::Python {
                shown,
                tracked,
                absolute,
                facts,
            } = file
            else {
                return None;
            };
            Some(from_python_facts(
                (**facts).clone(),
                shown,
                tracked.as_deref(),
                absolute,
                path_exists,
            ))
        })
        .collect()
}

/// Outside production, scripts and configuration, only private-import re-exports
/// can report a Python finding. These need a private module or a private name
/// imported at the top level. Keep generated targets in the survey too.
fn needs_python_graph(files: &[ExtractedFileFacts]) -> bool {
    files.iter().any(|file| {
        let ExtractedFileFacts::Python {
            shown,
            absolute,
            facts,
            ..
        } = file
        else {
            return false;
        };
        let zone = classify_file_zone(Path::new(shown));
        if zone != Zone::Test && !zone.is_generated_or_vendor() {
            return true;
        }
        let module = if absolute.ends_with("__init__.py") {
            absolute.parent().unwrap_or(absolute)
        } else {
            absolute
        };
        module.iter().any(|part| {
            part.to_str()
                .is_some_and(|s| s.split('.').any(|name| name.starts_with('_')))
        }) || facts.imports.iter().any(|import| {
            import.scope == ImportScope::TopLevel
                && import
                    .name
                    .as_deref()
                    .is_some_and(|name| name.starts_with('_'))
        })
    })
}

/// Evaluates the files in an on-disk survey, resolving Python imports once for both
/// entry-point collection and graph analysis.
pub fn evaluate_listed_graph(
    files: &[ExtractedFileFacts],
    workspace_root: Option<&Path>,
    listing: &Listing,
) -> Vec<GraphFinding> {
    let exists = |path: &Path| listing.exists(path);
    let mut findings = Vec::new();
    if needs_python_graph(files) {
        let modules = resolve_python_modules(files, &exists);
        let entry_points = collect_python_entry_points(&modules, listing);
        findings = analyze_modules(&modules, &entry_points);
    }
    findings.extend(evaluate_source_graph(
        files,
        workspace_root,
        &exists,
        &|path| std::fs::read_to_string(path).ok(),
    ));
    findings
}

pub fn evaluate_graph(
    files: &[ExtractedFileFacts],
    workspace_root: Option<&Path>,
    path_exists: &(dyn Fn(&Path) -> bool + Sync),
    read_file: &(dyn Fn(&Path) -> Option<String> + Sync),
    entry_points: &EntryPoints,
) -> Vec<GraphFinding> {
    let mut findings = Vec::new();
    if needs_python_graph(files) {
        findings = analyze_modules(&resolve_python_modules(files, path_exists), entry_points);
    }
    findings.extend(evaluate_source_graph(
        files,
        workspace_root,
        path_exists,
        read_file,
    ));
    findings
}

fn evaluate_source_graph(
    files: &[ExtractedFileFacts],
    workspace_root: Option<&Path>,
    path_exists: &(dyn Fn(&Path) -> bool + Sync),
    read_file: &(dyn Fn(&Path) -> Option<String> + Sync),
) -> Vec<GraphFinding> {
    enum SourceModule {
        Rust(RustWorkspaceModule),
        JavaScript(ModuleGraphFacts),
        Go(GoWorkspaceModule),
    }
    let mut findings = Vec::new();
    let modules: Vec<_> = files
        .par_iter()
        .filter_map(|file| {
            let ExtractedFileFacts::Source {
                language,
                shown,
                tracked,
                absolute,
                text,
            } = file
            else {
                return None;
            };
            let ctx = ExtractContext {
                shown,
                tracked: tracked.as_deref(),
                absolute,
                text,
                workspace_root,
                path_exists,
                read_file,
            };
            match language {
                GraphLanguage::Go => GoBackend.extract_module(&ctx).map(SourceModule::Go),
                GraphLanguage::Rust => RustBackend.extract_module(&ctx).map(SourceModule::Rust),
                GraphLanguage::JavaScript | GraphLanguage::TypeScript => JavaScriptBackend
                    .extract_facts(&ctx)
                    .map(SourceModule::JavaScript),
                GraphLanguage::Python => None,
            }
        })
        .collect();
    let mut rust = Vec::new();
    let mut js = Vec::new();
    let mut go = Vec::new();
    for module in modules {
        match module {
            SourceModule::Rust(module) => rust.push(module),
            SourceModule::JavaScript(module) => js.push(module),
            SourceModule::Go(module) => go.push(module),
        }
    }
    let rust = resolve_rust_workspace(rust, path_exists, read_file);
    for modules in [rust, js] {
        if !modules.is_empty() {
            findings.extend(analyze_modules(&modules, &EntryPoints::default()));
        }
    }
    if !go.is_empty() {
        findings.extend(analyze_go_workspace(&go));
    }
    findings
}

pub fn collect_python_entry_points(modules: &[ModuleGraphFacts], listing: &Listing) -> EntryPoints {
    if !modules.iter().any(|module| {
        module.language == GraphLanguage::Python
            && module.zone != Zone::Test
            && !module.zone.is_generated_or_vendor()
    }) {
        return EntryPoints::default();
    }
    let surveyed: HashSet<&str> = modules
        .iter()
        .filter(|m| m.language == GraphLanguage::Python)
        .map(|m| m.tracked.as_deref().unwrap_or(&m.shown))
        .collect();
    let mut entry_points =
        EntryPoints::registered_for(surveyed.iter().copied(), |path| listing.repo_file(path));
    let outside = listing.repo_texts(names_code_from_outside);
    let texts: Vec<_> = outside
        .iter()
        .filter(|(path, _)| !surveyed.contains(path.as_str()))
        .map(|(_, text)| text.as_str())
        .collect();
    entry_points.name_outside_batch(&texts);
    entry_points
}

pub fn build_python_map_snapshot(
    files: &[ExtractedFileFacts],
    path_exists: &(dyn Fn(&Path) -> bool + Sync),
    listing: &Listing,
) -> MapSnapshot {
    let modules = resolve_python_modules(files, path_exists);
    let entry_points = collect_python_entry_points(&modules, listing);
    build_map_snapshot(&modules, &entry_points)
}

#[test]
fn entry_points_require_an_eligible_python_module() {
    use crate::git_tree::Tree;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("README.md"), "outside_name()").unwrap();
    let listing = Listing::of(
        &[root.to_owned()],
        Tree {
            top: Some(root),
            shown_from: Some(root),
        },
        Some(root),
    );
    let view = SyntaxView::parse("");
    let files = [
        "samples/a.py",
        "vendor/b.py",
        "generated/c.py",
        "scripts/run.py",
    ]
    .map(|name| python_file_facts_from_view(name, Some(name), &root.join(name), "", &view));
    let modules = resolve_python_modules(&files, &|_| false);
    for count in [0, 3, 4] {
        let entry_points = collect_python_entry_points(&modules[..count], &listing);
        assert_eq!(entry_points.is_named_outside("outside_name"), count == 4);
    }
}

#[test]
fn test_only_graph_keeps_private_import_reexports() {
    let root = Path::new("/app");
    let sources = [
        (
            "tests/pkg/__init__.py",
            "from ._impl import Thing\n__all__ = ['Thing']",
        ),
        ("tests/pkg/_impl.py", "class Thing: pass"),
        ("tests/client.py", "from pkg._impl import Thing"),
    ];
    let files = sources
        .map(|(name, text)| python_file_facts(name, Some(name), &root.join(name), text).unwrap());
    let exists = |path: &Path| sources.iter().any(|(name, _)| root.join(name) == path);
    let findings = evaluate_graph(
        &files,
        Some(root),
        &exists,
        &|_| None,
        &EntryPoints::default(),
    );
    assert!(
        findings
            .iter()
            .any(|finding| finding.kind == xpd_graph::FindingKind::PrivateImportReexport)
    );
}

#[test]
fn test_only_graph_ignores_deferred_private_imports() {
    let path = Path::new("/app/tests/client.py");
    let file = python_file_facts(
        "tests/client.py",
        None,
        path,
        "def run():\n    from pkg import _helper",
    )
    .unwrap();
    assert!(!needs_python_graph(&[file]));
    let file = python_file_facts("tests/client.py", None, path, "from pkg import _helper").unwrap();
    assert!(needs_python_graph(&[file]));
}
