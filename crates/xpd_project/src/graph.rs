//! Per-file extraction and workspace-wide resolution against a single live snapshot.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use xpd_graph::{
    EntryPoints, ExtractContext, GraphFinding, GraphLanguage, LanguageBackend, MapSnapshot,
    ModuleGraphFacts, PythonBackend, analyze_modules, build_map_snapshot, from_python_facts,
    names_code_from_outside,
};
use xpd_lang_treesitter::{GoBackend, analyze_go_workspace, backend_for_path};
use xpd_python::module_facts::{
    PythonModuleFacts, extract_module_facts, extract_notebook_module_facts,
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
    let facts = if is_notebook(absolute) {
        extract_notebook_module_facts(text).ok()?
    } else {
        extract_module_facts(text)
    };
    Some(ExtractedFileFacts::Python {
        shown: shown.to_owned(),
        tracked: tracked.map(str::to_owned),
        absolute: absolute.to_owned(),
        facts: Box::new(facts),
    })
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
    path_exists: &dyn Fn(&Path) -> bool,
) -> Vec<ModuleGraphFacts> {
    files
        .iter()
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

pub fn evaluate_graph(
    files: &[ExtractedFileFacts],
    workspace_root: Option<&Path>,
    path_exists: &dyn Fn(&Path) -> bool,
    read_file: &dyn Fn(&Path) -> Option<String>,
    entry_points: &EntryPoints,
) -> Vec<GraphFinding> {
    let mut findings = analyze_modules(&resolve_python_modules(files, path_exists), entry_points);
    let mut rust = Vec::new();
    let mut js = Vec::new();
    let mut go = Vec::new();
    for file in files {
        let ExtractedFileFacts::Source {
            language,
            shown,
            tracked,
            absolute,
            text,
        } = file
        else {
            continue;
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
            GraphLanguage::Go => {
                if let Some(module) = GoBackend.extract_module(&ctx) {
                    go.push(module);
                }
            }
            GraphLanguage::Rust => {
                if let Some(module) =
                    backend_for_path(absolute).and_then(|backend| backend.extract_facts(&ctx))
                {
                    rust.push(module);
                }
            }
            GraphLanguage::JavaScript | GraphLanguage::TypeScript => {
                if let Some(module) =
                    backend_for_path(absolute).and_then(|backend| backend.extract_facts(&ctx))
                {
                    js.push(module);
                }
            }
            GraphLanguage::Python => {}
        }
    }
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
    path_exists: &dyn Fn(&Path) -> bool,
    listing: &Listing,
) -> MapSnapshot {
    let modules = resolve_python_modules(files, path_exists);
    let entry_points = collect_python_entry_points(&modules, listing);
    build_map_snapshot(&modules, &entry_points)
}
