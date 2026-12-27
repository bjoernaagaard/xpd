//! Tree-sitter language backends and fallback rules for workspace snapshots.

mod go;
mod javascript;
pub mod rules;
mod rust;

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use ast_grep_core::tree_sitter::StrDoc;
use ast_grep_language::SupportLang;
use xpd_graph::{
    Bindings, ExtractContext, GraphLanguage, LanguageBackend, ModuleGraphFacts, SymbolDefinition,
    Zone,
};

pub use go::{GoBackend, GoWorkspaceModule, analyze_go_workspace};
pub use javascript::JavaScriptBackend;
pub use rust::{RustBackend, RustWorkspaceModule, resolve_rust_workspace};

type Node<'t> = ast_grep_core::Node<'t, StrDoc<SupportLang>>;

pub fn all_backends() -> [&'static dyn LanguageBackend; 3] {
    [&RustBackend, &GoBackend, &JavaScriptBackend]
}

pub fn backend_for_path(path: &Path) -> Option<&'static dyn LanguageBackend> {
    all_backends()
        .into_iter()
        .find(|backend| backend.supports_path(path))
}

fn ancestors<'a>(ctx: &'a ExtractContext<'_>) -> impl Iterator<Item = &'a Path> {
    ctx.absolute
        .ancestors()
        .skip(1)
        .take_while(|dir| ctx.workspace_root.is_none_or(|root| dir.starts_with(root)))
}

/// Normalize absolute snapshot paths without consulting the host filesystem.
fn normalized(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            part => result.push(part),
        }
    }
    result
}

fn facts(ctx: &ExtractContext<'_>, language: GraphLanguage, root: &Node<'_>) -> ModuleGraphFacts {
    let path = Path::new(ctx.tracked.unwrap_or(ctx.shown));
    let zone = if xpd_graph::classify_file_zone(path) == Zone::Vendor {
        Zone::Vendor
    } else if xpd_graph::is_generated_content(path, ctx.text) {
        Zone::Generated
    } else {
        Zone::Production
    };
    ModuleGraphFacts {
        language,
        zone,
        shown: ctx.shown.to_owned(),
        tracked: ctx.tracked.map(str::to_owned),
        file: ctx.absolute.to_owned(),
        module_name: None,
        loc: ctx.text.lines().count(),
        statements: root
            .named_children()
            .filter(|n| !n.kind().ends_with("comment"))
            .count(),
        doc: None,
        imports: Vec::new(),
        exports: xpd_graph::ExportSurface::default(),
        definitions: Vec::new(),
        references: xpd_graph::ModuleReferences::default(),
        forwards: Vec::new(),
        entry_points: xpd_graph::ModuleEntryPoints::default(),
        bindings: Bindings::Static,
        dotted_aliases: Vec::new(),
        compat_reexport_import_lines: None,
        unread_init_candidates: Vec::new(),
        suppress_orphan: false,
    }
}

fn identifiers(node: &Node<'_>, skip: Option<usize>) -> BTreeSet<String> {
    node.dfs()
        .filter(|n| {
            Some(n.node_id()) != skip
                && matches!(
                    n.kind().as_ref(),
                    "identifier"
                        | "type_identifier"
                        | "field_identifier"
                        | "shorthand_property_identifier"
                )
        })
        .map(|n| n.text().into_owned())
        .collect()
}

fn definition(
    node: &Node<'_>,
    name: &Node<'_>,
    decorated: bool,
    is_exported: bool,
) -> SymbolDefinition {
    SymbolDefinition {
        name: name.text().into_owned(),
        line: name.start_pos().line() + 1,
        references: identifiers(node, Some(name.node_id())),
        decorated,
        is_exported,
        ..SymbolDefinition::default()
    }
}

#[cfg(test)]
mod tests;
