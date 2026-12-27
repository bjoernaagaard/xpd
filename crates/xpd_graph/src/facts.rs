//! Serializable facts at the boundary between language-specific extraction and graph analysis.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Zone;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GraphLanguage {
    Python,
    Rust,
    Go,
    JavaScript,
    TypeScript,
}

impl GraphLanguage {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Python => "Python",
            Self::Rust => "Rust",
            Self::Go => "Go",
            Self::JavaScript | Self::TypeScript => "JavaScript or TypeScript",
        }
    }
}

/// Only top-level imports run eagerly. Every scope counts towards package coupling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImportScope {
    TopLevel,
    Deferred,
    TypeChecking,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Bindings {
    Static,
    #[default]
    Dynamic,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportEdge {
    /// Resolved absolute path in the same workspace snapshot as the importer.
    pub target: PathBuf,
    /// Imported symbol, or none for an import of the entire module.
    pub name: Option<String>,
    pub bound: String,
    pub line: usize,
    pub scope: ImportScope,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ExportSurface {
    pub has_explicit_all: bool,
    pub static_exports: Option<Vec<String>>,
    pub is_facade: bool,
}

impl ExportSurface {
    /// An explicit but dynamic export list proves no names public.
    pub fn exports(&self, name: &str) -> bool {
        match &self.static_exports {
            Some(names) => names.iter().any(|exported| exported == name),
            None => !self.has_explicit_all && !name.starts_with('_'),
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolDefinition {
    pub name: String,
    pub line: usize,
    pub decorated: bool,
    pub parameters: Option<Vec<String>>,
    pub references: BTreeSet<String>,
    pub thin_wrapper_callee: Option<String>,
    pub route_or_overload_decorated: bool,
    pub body_statements: Option<usize>,
    pub is_exported: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolCall {
    pub name: String,
    pub line: usize,
    /// First line of the enclosing statement, including multiline calls.
    pub statement_line: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ForwarderDirection {
    MethodToFunction,
    FunctionToMethod,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForwarderFact {
    pub direction: ForwarderDirection,
    pub class_name: String,
    pub method: String,
    pub function: String,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DottedAliasFact {
    pub left: String,
    pub module_binding: String,
    pub attr: String,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnreadInitFact {
    pub class_name: String,
    pub param: String,
    pub attr: String,
    pub line: usize,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleEntryPoints {
    pub has_main_guard: bool,
    pub is_root: bool,
    pub is_init: bool,
    pub is_entrypoint: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleReferences {
    /// Identifier counts include definitions, imports, and uses.
    pub mentions: BTreeMap<String, usize>,
    pub import_mentions: BTreeMap<String, usize>,
    pub top_level_mentions: BTreeSet<String>,
    pub quoted: BTreeSet<String>,
    pub quoted_modules: BTreeSet<String>,
    /// Includes methods and nested functions for ambiguity checks.
    pub function_names: Vec<String>,
    pub calls: Vec<SymbolCall>,
    pub external_attr_reads: BTreeSet<String>,
    pub class_self_reads: BTreeMap<String, BTreeSet<String>>,
    pub class_bases: Vec<(String, Vec<String>)>,
}

/// One surveyed module. All source lines are one-based.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleGraphFacts {
    pub language: GraphLanguage,
    pub shown: String,
    pub tracked: Option<String>,
    pub file: PathBuf,
    pub module_name: Option<String>,
    pub zone: Zone,
    pub loc: usize,
    pub statements: usize,
    pub doc: Option<String>,
    pub imports: Vec<ImportEdge>,
    pub exports: ExportSurface,
    pub definitions: Vec<SymbolDefinition>,
    pub references: ModuleReferences,
    pub forwards: Vec<ForwarderFact>,
    pub entry_points: ModuleEntryPoints,
    pub bindings: Bindings,
    pub dotted_aliases: Vec<DottedAliasFact>,
    /// Import lines when the entire module is a compatibility re-export.
    pub compat_reexport_import_lines: Option<Vec<usize>>,
    pub unread_init_candidates: Vec<UnreadInitFact>,
    /// The backend found an external declaration or another possible dynamic importer.
    pub suppress_orphan: bool,
}

/// File and resolution callbacks for a single workspace snapshot, including unsaved edits.
pub struct ExtractContext<'a> {
    pub shown: &'a str,
    pub tracked: Option<&'a str>,
    pub absolute: &'a Path,
    pub text: &'a str,
    pub workspace_root: Option<&'a Path>,
    pub path_exists: &'a dyn Fn(&Path) -> bool,
    pub read_file: &'a dyn Fn(&Path) -> Option<String>,
}

/// Backends resolve imports and project metadata through the supplied snapshot.
pub trait LanguageBackend: Send + Sync {
    fn language(&self) -> GraphLanguage;
    fn supports_path(&self, path: &Path) -> bool;
    fn extract_facts(&self, ctx: &ExtractContext<'_>) -> Option<ModuleGraphFacts>;
}
