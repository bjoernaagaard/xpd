//! `untangle/private-import-reexport`: a private import that an ancestor package already
//! re-exports as the same object, and the binding-preserving import that replaces it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::imports::ImportScope;
use crate::repo_tree::FindingPlace;
use crate::syntax::Node;
use serde::{Deserialize, Serialize};

use super::module_graph::ModuleImportGraph;
use super::python_facts::{Bindings, SurveyedModule};
use super::{Finding, UntangleKind};

/// One public package binding that resolves to a private module attribute.
#[derive(Debug, Clone)]
struct PublicReexport {
    package_idx: usize,
    module: String,
    symbol: String,
}

fn has_private_segment(dotted: &str) -> bool {
    dotted.split('.').any(|seg| seg.starts_with('_'))
}

fn is_ancestor_package(module: &str, target_module: &str) -> bool {
    target_module
        .strip_prefix(module)
        .is_some_and(|rest| rest.starts_with('.'))
}

fn top_package(dotted: &str) -> &str {
    dotted.split('.').next().unwrap_or(dotted)
}

/// Whether `module` writes `name` exactly once, so the import that binds it is never rebound,
/// conditionally replaced or shadowed by a definition.
fn bound_once(module: &SurveyedModule, name: &str) -> bool {
    module.facts.mentions.get(name).copied() == Some(1)
}

/// Finds cross-package `from pkg._private import name` imports whose object an ancestor package
/// of the private module re-exports in its static `__all__`.
///
/// Importing `pkg._private` already runs every ancestor package first, so importing the name from
/// the ancestor runs the same modules in the same order. The name must be bound once in every
/// module of the re-export chain, so both imports read the same module attribute.
pub(super) fn private_import_reexport_findings(
    modules: &[SurveyedModule],
    graph: &ModuleImportGraph<'_>,
) -> Vec<Finding> {
    let index: HashMap<&Path, usize> = modules
        .iter()
        .enumerate()
        .map(|(idx, m)| (m.file.as_path(), idx))
        .collect();

    let reexports = public_paths(modules, &index);
    let mut findings = Vec::new();
    for (caller_idx, caller) in modules.iter().enumerate() {
        if caller.facts.bindings == Bindings::Dynamic || caller.facts.zone.is_generated_or_vendor()
        {
            continue;
        }
        let mut statements = BTreeMap::<usize, Vec<Promotion>>::new();
        for imp in &caller.facts.imports {
            let Some(imp_name) = imp.name.as_deref() else {
                continue;
            };
            if imp.scope != ImportScope::TopLevel {
                continue;
            }
            let Some(&target_idx) = index.get(imp.module.as_path()) else {
                continue;
            };
            let Some(target_dotted) = modules[target_idx].facts.module_name.as_deref() else {
                continue;
            };
            let private_symbol = imp_name.starts_with('_') && !imp_name.starts_with("__");
            if target_idx == caller_idx
                || !(has_private_segment(target_dotted) || private_symbol)
                || caller
                    .facts
                    .module_name
                    .as_deref()
                    .is_none_or(|own| top_package(own) == top_package(target_dotted))
                || caller_binding_ambiguous(caller, &imp.bound, imp_name, &imp.module)
            {
                continue;
            }
            let Some(origin) = resolve_origin(modules, &index, &imp.module, imp_name) else {
                continue;
            };
            let Some(cands) = reexports.get(&origin) else {
                continue;
            };
            let valid: Vec<&PublicReexport> = cands
                .iter()
                .filter(|cand| {
                    cand.package_idx != caller_idx
                        && is_ancestor_package(&cand.module, target_dotted)
                        && !graph.reaches(cand.package_idx, caller_idx)
                })
                .collect();
            let Some(primary) = valid.first() else {
                continue;
            };
            statements.entry(imp.line).or_default().push(Promotion {
                name: imp_name.to_owned(),
                bound: imp.bound.clone(),
                package: primary.module.clone(),
                public: primary.symbol.clone(),
            });
        }
        for (line, promotions) in statements {
            let evidence = promotions
                .iter()
                .map(|p| {
                    format!(
                        "`{}` is publicly re-exported as `from {} import {}`.",
                        p.name, p.package, p.public
                    )
                })
                .collect::<Vec<_>>()
                .join(" ");
            findings.push(Finding {
                kind: UntangleKind::PrivateImportReexport,
                places: vec![FindingPlace::line(&caller.shown, line)],
                evidence,
                symbol: serde_json::to_string(&promotions).ok(),
            });
        }
    }
    findings
}

/// Finds production non-`__init__.py` modules importing a single-underscore `_helper` from a
/// public-named sibling module in the same top-level package.
pub(super) fn intra_package_private_import_findings(modules: &[SurveyedModule]) -> Vec<Finding> {
    let index: HashMap<&Path, usize> = modules
        .iter()
        .enumerate()
        .map(|(idx, m)| (m.file.as_path(), idx))
        .collect();
    let mut findings = Vec::new();
    for (caller_idx, caller) in modules.iter().enumerate() {
        if caller.facts.zone != crate::zones::Zone::Production
            || super::python_facts::is_init_py(&caller.file)
        {
            continue;
        }
        let Some(own_dotted) = caller.facts.module_name.as_deref() else {
            continue;
        };
        let mut by_line: BTreeMap<usize, Vec<(String, String)>> = BTreeMap::new();
        for imp in &caller.facts.imports {
            let Some(imp_name) = imp.name.as_deref() else {
                continue;
            };
            if !imp_name.starts_with('_') || imp_name.starts_with("__") {
                continue;
            }
            let Some(&target_idx) = index.get(imp.module.as_path()) else {
                continue;
            };
            if target_idx == caller_idx {
                continue;
            }
            let target = &modules[target_idx];
            if super::python_facts::is_init_py(&target.file)
                || target
                    .file
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|stem| stem.starts_with('_'))
            {
                continue;
            }
            let Some(target_dotted) = target.facts.module_name.as_deref() else {
                continue;
            };
            if top_package(own_dotted) != top_package(target_dotted) {
                continue;
            }
            by_line
                .entry(imp.line)
                .or_default()
                .push((target_dotted.to_owned(), imp_name.to_owned()));
        }
        for (line, items) in by_line {
            let names: Vec<String> = items
                .iter()
                .map(|(target, name)| format!("`{target}.{name}`"))
                .collect();
            findings.push(Finding {
                kind: UntangleKind::IntraPackagePrivateImport,
                places: vec![FindingPlace::line(&caller.shown, line)],
                evidence: format!(
                    "Imports module-private helper {} from a public sibling module. Promote the helper to a public name or move it to a shared `_internal` module.",
                    names.join(", ")
                ),
                symbol: items.first().map(|(_, name)| name.clone()),
            });
        }
    }
    findings
}

/// Finds production non-`__init__.py` module-level assignments `name = mod.attr` where `mod`
/// resolves to another surveyed workspace module that defines or binds `attr`.
pub(super) fn dotted_symbol_alias_findings(modules: &[SurveyedModule]) -> Vec<Finding> {
    let index: HashMap<&Path, usize> = modules
        .iter()
        .enumerate()
        .map(|(idx, m)| (m.file.as_path(), idx))
        .collect();
    let mut findings = Vec::new();
    for (caller_idx, caller) in modules.iter().enumerate() {
        if caller.facts.zone != crate::zones::Zone::Production
            || super::python_facts::is_init_py(&caller.file)
            || caller.facts.dotted_aliases.is_empty()
        {
            continue;
        }
        for cand in &caller.facts.dotted_aliases {
            let Some(imp) = caller.facts.imports.iter().find(|imp| {
                imp.scope == ImportScope::TopLevel
                    && imp.name.is_none()
                    && imp.bound == cand.module_binding
            }) else {
                continue;
            };
            let Some(&target_idx) = index.get(imp.module.as_path()) else {
                continue;
            };
            if target_idx == caller_idx {
                continue;
            }
            let target = &modules[target_idx];
            let target_has_attr = target.facts.definitions.iter().any(|d| d.name == cand.attr)
                || target.facts.imports.iter().any(|i| i.bound == cand.attr)
                || target
                    .facts
                    .static_all
                    .as_deref()
                    .is_some_and(|all| all.iter().any(|name| name == &cand.attr));
            if !target_has_attr {
                continue;
            }
            let target_label = target.facts.module_name.as_deref().unwrap_or(&target.shown);
            findings.push(Finding {
                kind: UntangleKind::DottedSymbolAlias,
                places: vec![FindingPlace::line(&caller.shown, cand.line)],
                evidence: format!(
                    "`{} = {}.{}` re-aliases `{target_label}.{}`. Import `{}` directly from `{target_label}` and remove this alias.",
                    cand.left, cand.module_binding, cand.attr, cand.attr, cand.attr
                ),
                symbol: Some(cand.left.clone()),
            });
        }
    }
    findings
}

fn public_paths(
    modules: &[SurveyedModule],
    index: &HashMap<&Path, usize>,
) -> BTreeMap<(PathBuf, String), Vec<PublicReexport>> {
    let mut reexports: BTreeMap<(PathBuf, String), Vec<PublicReexport>> = BTreeMap::new();
    for (package_idx, pub_mod) in modules.iter().enumerate() {
        if pub_mod.facts.bindings == Bindings::Dynamic
            || pub_mod.facts.zone.is_generated_or_vendor()
        {
            continue;
        }
        let Some(pub_dotted) = pub_mod.facts.module_name.as_deref() else {
            continue;
        };
        let Some(static_all) = pub_mod.facts.static_all.as_deref() else {
            continue;
        };
        if has_private_segment(pub_dotted) || !super::python_facts::is_init_py(&pub_mod.file) {
            continue;
        }
        let exported_names: HashSet<_> = static_all.iter().map(String::as_str).collect();
        for imp in &pub_mod.facts.imports {
            let exported = imp.bound.as_str();
            let Some(orig_name) = imp.name.as_deref() else {
                continue;
            };
            if imp.scope != ImportScope::TopLevel
                || exported.starts_with('_')
                || !exported_names.contains(exported)
                || !bound_once(pub_mod, exported)
            {
                continue;
            }
            let Some(origin) = resolve_origin(modules, index, &imp.module, orig_name) else {
                continue;
            };
            reexports.entry(origin).or_default().push(PublicReexport {
                package_idx,
                module: pub_dotted.to_owned(),
                symbol: exported.to_owned(),
            });
        }
    }
    for bucket in reexports.values_mut() {
        bucket.sort_by(|a, b| {
            (a.module.matches('.').count(), &a.module, &a.symbol).cmp(&(
                b.module.matches('.').count(),
                &b.module,
                &b.symbol,
            ))
        });
        bucket.dedup_by(|a, b| a.module == b.module && a.symbol == b.symbol);
    }

    reexports
}

/// Whether the caller binds `bound` more than once, or imports the private name more than once,
/// so the import being replaced is not the only source of that name.
fn caller_binding_ambiguous(
    caller: &SurveyedModule,
    bound: &str,
    imp_name: &str,
    module: &Path,
) -> bool {
    caller
        .facts
        .imports
        .iter()
        .filter(|i| i.bound == bound)
        .count()
        != 1
        || caller
            .facts
            .imports
            .iter()
            .filter(|i| i.module == module && i.name.as_deref() == Some(imp_name))
            .count()
            != 1
        || caller.facts.definitions.iter().any(|d| d.name == bound)
}

/// Follows `from x import name` hops to the module that defines `start_sym`. Every hop must bind
/// the name once, so the chain names one module attribute.
fn resolve_origin(
    modules: &[SurveyedModule],
    index: &HashMap<&Path, usize>,
    start_file: &Path,
    start_sym: &str,
) -> Option<(PathBuf, String)> {
    let mut cur_file = start_file.to_path_buf();
    let mut cur_sym = start_sym.to_owned();
    for _ in 0..4 {
        let module = &modules[*index.get(cur_file.as_path())?];
        if module.facts.bindings == Bindings::Dynamic {
            return None;
        }
        let mut hops = module
            .facts
            .imports
            .iter()
            .filter(|imp| imp.bound == cur_sym && imp.name.is_some());
        let Some(hop) = hops.next() else {
            return Some((cur_file, cur_sym));
        };
        if hops.next().is_some()
            || hop.scope != ImportScope::TopLevel
            || !bound_once(module, &cur_sym)
        {
            return None;
        }
        cur_sym = hop.name.clone()?;
        cur_file.clone_from(&hop.module);
    }
    None
}

/// A proven public path and the local binding that must survive the move.
#[derive(Serialize, Deserialize)]
struct Promotion {
    name: String,
    bound: String,
    package: String,
    public: String,
}

/// Plan one replacement per statement. Names sharing the same package keep their
/// original formatting, including any comments within the import list.
pub(crate) fn reexport_rewrite(stmt: &Node<'_>, encoded: &str) -> Option<String> {
    let promotions: Vec<Promotion> = serde_json::from_str(encoded).ok()?;
    let module = stmt.field("module_name")?;
    let mut imports = Vec::new();
    let mut pending: HashMap<_, _> = promotions.iter().map(|p| (p.name.as_str(), p)).collect();
    for item in stmt.field_children("name") {
        let name = item.field("name").unwrap_or_else(|| item.clone());
        let bound = item.field("alias").unwrap_or_else(|| name.clone());
        if let Some(p) = pending.remove(name.text().as_ref()) {
            if p.bound != bound.text() {
                return None;
            }
            let replacement = if p.public == p.name {
                item.text().into_owned()
            } else if p.public == p.bound {
                p.public.clone()
            } else {
                format!("{} as {}", p.public, p.bound)
            };
            imports.push((item, p.package.clone(), replacement));
        } else {
            let original = item.text().into_owned();
            imports.push((item, module.text().into_owned(), original));
        }
    }
    if promotions.is_empty() || !pending.is_empty() {
        return None;
    }
    let package = &imports.first()?.1;
    if imports.iter().all(|(_, path, _)| path == package) {
        let start = stmt.range().start;
        let mut text = stmt.text().into_owned();
        for (item, _, replacement) in imports.iter().rev() {
            text.replace_range(
                item.range().start - start..item.range().end - start,
                replacement,
            );
        }
        text.replace_range(
            module.range().start - start..module.range().end - start,
            package,
        );
        return Some(text);
    }
    let mut lines = Vec::new();
    let mut comments = stmt.dfs().filter(|n| n.kind() == "comment").peekable();
    for (item, path, binding) in imports {
        while let Some(comment) = comments.next_if(|n| n.range().start < item.range().start) {
            lines.push(comment.text().into_owned());
        }
        lines.push(format!("from {path} import {binding}"));
    }
    lines.extend(comments.map(|n| n.text().into_owned()));
    Some(lines.join("\n"))
}
