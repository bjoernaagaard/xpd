//! JavaScript and TypeScript module edges from relative source imports.

use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};

use crate::javascript::{self, JsBindings};
use crate::ledger::FindingPlace;
use crate::syntax::{Node, Root};

use super::{
    Finding, UntangleKind, dependency_cycles::dependency_cycles, module_graph::ModuleImportEdge,
};

const JS_EXTENSIONS: &[&str] = &["ts", "tsx", "js", "jsx", "mts", "mjs", "cts", "cjs"];

pub(super) struct Module {
    pub(super) shown: String,
    pub(super) tracked: Option<String>,
    pub(super) path: PathBuf,
    pub(super) lines: usize,
    imports: Vec<(String, bool)>,
}

impl Module {
    pub(super) fn read(
        shown: String,
        tracked: Option<String>,
        path: PathBuf,
        lines: usize,
        root: &Root,
    ) -> Self {
        let module = root.root();
        let bindings = JsBindings::read(&module);
        let imports = module
            .dfs()
            .filter_map(|node| {
                if node.kind() == "call_expression" && bindings.is_local_require(&node) {
                    return None;
                }
                let source = javascript::module_source(&node)?;
                if !source.starts_with("./") && !source.starts_with("../") {
                    return None;
                }
                Some((source, eager_import(&node)))
            })
            .collect();
        Self {
            shown,
            tracked,
            path,
            lines,
            imports,
        }
    }

    pub(super) fn key(&self) -> &str {
        self.tracked.as_deref().unwrap_or(&self.shown)
    }
}

pub(super) fn module_edges(modules: &[Module]) -> Vec<ModuleImportEdge> {
    let index: HashMap<_, _> = modules
        .iter()
        .enumerate()
        .map(|(id, module)| (module.path.as_path(), id))
        .collect();
    let mut edges = BTreeMap::new();
    for (from, module) in modules.iter().enumerate() {
        let Some(dir) = module.path.parent() else {
            continue;
        };
        for (source, eager) in &module.imports {
            let base = normalized_path(&dir.join(source));
            if let Some(to) = resolve_module(&base, &index)
                && to != from
            {
                edges
                    .entry((from, to))
                    .and_modify(|current| *current |= *eager)
                    .or_insert(*eager);
            }
        }
    }
    edges
        .into_iter()
        .map(|((from, to), eager)| ModuleImportEdge { from, to, eager })
        .collect()
}

pub(super) fn cycle_findings(modules: &[Module], edges: &[ModuleImportEdge]) -> Vec<Finding> {
    let eager = edges
        .iter()
        .filter(|edge| edge.eager)
        .map(|edge| (edge.from, edge.to))
        .collect();
    dependency_cycles(modules.len(), &eager)
        .into_iter()
        .map(|cycle| {
            let mut keys: Vec<_> = cycle.iter().map(|&index| modules[index].key()).collect();
            keys.sort_unstable();
            let mut places: Vec<_> = cycle
                .iter()
                .map(|&index| FindingPlace::file(&modules[index].shown))
                .collect();
            places.sort();
            let names: Vec<_> = places.iter().map(|place| place.path.as_str()).collect();
            Finding {
                kind: UntangleKind::ImportCycle,
                key: format!("javascript-cycle\n{}", keys.join("\n")),
                evidence: format!(
                    "JavaScript or TypeScript modules form a dependency cycle: {}.",
                    names.join(", ")
                ),
                weight: places.len() * 100,
                places,
            }
        })
        .collect()
}

fn eager_import(node: &Node<'_>) -> bool {
    if node.kind() != "call_expression" {
        let declaration = if node.kind() == "import_require_clause" {
            node.parent().unwrap_or_else(|| node.clone())
        } else {
            node.clone()
        };
        let type_only = declaration.children().any(|child| child.kind() == "type")
            || node
                .dfs()
                .filter(|child| {
                    matches!(
                        child.kind().as_ref(),
                        "import_specifier" | "export_specifier"
                    )
                })
                .map(|specifier| specifier.children().any(|child| child.kind() == "type"))
                .reduce(|all, current| all && current)
                .unwrap_or(false)
                && !node.dfs().any(|child| {
                    child.kind() == "import_clause"
                        && child.named_children().any(|child| {
                            matches!(child.kind().as_ref(), "identifier" | "namespace_import")
                        })
                });
        return !type_only;
    }
    node.field("function").is_some_and(|function| {
        function.text() == "require"
            || function.text() == "import"
                && node
                    .ancestors()
                    .find(|parent| parent.kind() != "parenthesized_expression")
                    .is_some_and(|parent| parent.kind() == "await_expression")
    }) && !node.ancestors().any(|ancestor| {
        javascript::is_function(&ancestor)
            || matches!(
                ancestor.kind().as_ref(),
                "if_statement"
                    | "switch_case"
                    | "switch_default"
                    | "ternary_expression"
                    | "catch_clause"
                    | "for_statement"
                    | "for_in_statement"
                    | "while_statement"
                    | "do_statement"
            )
            || ancestor.kind() == "binary_expression"
                && ancestor
                    .field("operator")
                    .is_some_and(|op| matches!(op.text().as_ref(), "&&" | "||" | "??"))
                && ancestor
                    .field("right")
                    .is_some_and(|right| right.range().contains(&node.range().start))
    })
}

fn normalized_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            part => normalized.push(part),
        }
    }
    normalized
}

fn resolve_module(base: &Path, index: &HashMap<&Path, usize>) -> Option<usize> {
    if let Some(&hit) = index.get(base) {
        return Some(hit);
    }
    let extensions = match base.extension().and_then(|extension| extension.to_str()) {
        Some("js") => &["ts", "tsx"][..],
        Some("jsx") => &["tsx"],
        Some("mjs") => &["mts"],
        Some("cjs") => &["cts"],
        _ => JS_EXTENSIONS,
    };
    extensions
        .iter()
        .find_map(|extension| {
            let candidate = if matches!(
                base.extension().and_then(|extension| extension.to_str()),
                Some("js" | "jsx" | "mjs" | "cjs")
            ) {
                base.with_extension(extension)
            } else {
                let mut filename = base.file_name()?.to_os_string();
                filename.push(".");
                filename.push(extension);
                base.with_file_name(filename)
            };
            index.get(candidate.as_path()).copied()
        })
        .or_else(|| {
            JS_EXTENSIONS.iter().find_map(|extension| {
                index
                    .get(base.join("index").with_extension(extension).as_path())
                    .copied()
            })
        })
}
