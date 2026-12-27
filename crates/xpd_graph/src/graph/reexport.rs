//! `untangle/private-import-reexport`: a private import that an ancestor package already
//! re-exports as the same object, and the binding-preserving import that replaces it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::ModuleImportGraph;
use crate::{
    Bindings, EntryPoints, FindingKind, FindingPlace, GraphFinding, ImportScope, ModuleGraphFacts,
    Promotion, Zone,
};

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
fn bound_once(module: &ModuleGraphFacts, name: &str) -> bool {
    module.references.mentions.get(name).copied() == Some(1)
}

impl ModuleImportGraph<'_> {
    /// Finds cross-package `from pkg._private import name` imports whose object an ancestor package
    /// of the private module re-exports in its static `__all__`.
    ///
    /// Importing `pkg._private` already runs every ancestor package first, so importing the name from
    /// the ancestor runs the same modules in the same order. The name must be bound once in every
    /// module of the re-export chain, so both imports read the same module attribute.
    pub fn private_import_reexports(&self) -> Vec<GraphFinding> {
        let modules = self.modules;
        let index = &self.index;

        let reexports = public_paths(modules, index);
        let mut findings = Vec::new();
        for (caller_idx, caller) in modules.iter().enumerate() {
            if caller.bindings == Bindings::Dynamic || caller.zone.is_generated_or_vendor() {
                continue;
            }
            let mut statements = BTreeMap::<usize, Vec<Promotion>>::new();
            for imp in &caller.imports {
                let Some(imp_name) = imp.name.as_deref() else {
                    continue;
                };
                if imp.scope != ImportScope::TopLevel {
                    continue;
                }
                let Some(&target_idx) = index.get(imp.target.as_path()) else {
                    continue;
                };
                let Some(target_dotted) = modules[target_idx].module_name.as_deref() else {
                    continue;
                };
                let private_symbol = imp_name.starts_with('_') && !imp_name.starts_with("__");
                if target_idx == caller_idx
                    || !(has_private_segment(target_dotted) || private_symbol)
                    || caller
                        .module_name
                        .as_deref()
                        .is_none_or(|own| top_package(own) == top_package(target_dotted))
                    || caller_binding_ambiguous(caller, &imp.bound, imp_name, &imp.target)
                {
                    continue;
                }
                let Some(origin) = resolve_origin(modules, index, &imp.target, imp_name) else {
                    continue;
                };
                let Some(cands) = reexports.get(&origin) else {
                    continue;
                };
                let Some(primary) = cands.iter().find(|cand| {
                    cand.package_idx != caller_idx
                        && is_ancestor_package(&cand.module, target_dotted)
                        && !self.reaches(cand.package_idx, caller_idx)
                }) else {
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
                findings.push(GraphFinding {
                    kind: FindingKind::PrivateImportReexport,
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
    pub fn intra_package_private_imports(&self) -> Vec<GraphFinding> {
        let modules = self.modules;
        let index = &self.index;
        let mut findings = Vec::new();
        for (caller_idx, caller) in modules.iter().enumerate() {
            if caller.zone != Zone::Production || caller.entry_points.is_init {
                continue;
            }
            let Some(own_dotted) = caller.module_name.as_deref() else {
                continue;
            };
            let mut by_line: BTreeMap<usize, Vec<(String, String)>> = BTreeMap::new();
            for imp in &caller.imports {
                let Some(imp_name) = imp.name.as_deref() else {
                    continue;
                };
                if !imp_name.starts_with('_') || imp_name.starts_with("__") {
                    continue;
                }
                let Some(&target_idx) = index.get(imp.target.as_path()) else {
                    continue;
                };
                if target_idx == caller_idx {
                    continue;
                }
                let target = &modules[target_idx];
                if target.entry_points.is_init
                    || target
                        .file
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .is_some_and(|stem| stem.starts_with('_'))
                {
                    continue;
                }
                let Some(target_dotted) = target.module_name.as_deref() else {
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
                findings.push(GraphFinding {
                    kind: FindingKind::IntraPackagePrivateImport,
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
    pub fn dotted_symbol_aliases(&self) -> Vec<GraphFinding> {
        let modules = self.modules;
        let index = &self.index;
        let mut findings = Vec::new();
        for (caller_idx, caller) in modules.iter().enumerate() {
            if caller.zone != Zone::Production
                || caller.entry_points.is_init
                || caller.dotted_aliases.is_empty()
            {
                continue;
            }
            for cand in &caller.dotted_aliases {
                let Some(imp) = caller.imports.iter().find(|imp| {
                    imp.scope == ImportScope::TopLevel
                        && imp.name.is_none()
                        && imp.bound == cand.module_binding
                }) else {
                    continue;
                };
                let Some(&target_idx) = index.get(imp.target.as_path()) else {
                    continue;
                };
                if target_idx == caller_idx {
                    continue;
                }
                let target = &modules[target_idx];
                let target_has_attr = target.definitions.iter().any(|d| d.name == cand.attr)
                    || target.imports.iter().any(|i| i.bound == cand.attr)
                    || target
                        .exports
                        .static_exports
                        .as_deref()
                        .is_some_and(|all| all.iter().any(|name| name == &cand.attr));
                if !target_has_attr {
                    continue;
                }
                let target_label = target.module_name.as_deref().unwrap_or(&target.shown);
                findings.push(GraphFinding {
                    kind: FindingKind::DottedSymbolAlias,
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

    /// Production non-`__init__.py` modules whose body only re-exports symbols from other
    /// surveyed workspace modules (plus optional `__all__`, aliases, or `warnings.warn`).
    pub fn reexport_compat_modules(&self, entry_points: &EntryPoints) -> Vec<GraphFinding> {
        let mut findings = Vec::new();
        for module in self.modules {
            let file_name = module.file.file_name().and_then(|n| n.to_str());
            let ext = module.file.extension().and_then(|e| e.to_str());
            let Some(reexport_lines) = module.compat_reexport_import_lines.as_deref() else {
                continue;
            };
            if module.zone != Zone::Production
                || module.entry_points.is_init
                || matches!(file_name, Some("__main__.py" | "conftest.py"))
                || ext == Some("pyi")
                || module.bindings != Bindings::Static
                || module.named_outside(entry_points)
            {
                continue;
            }
            let all_workspace_imports = !reexport_lines.is_empty()
                && reexport_lines.iter().all(|&line| {
                    module.imports.iter().any(|imp| {
                        imp.line == line && self.index.contains_key(imp.target.as_path())
                    })
                });
            if !all_workspace_imports {
                continue;
            }
            findings.push(GraphFinding {
                kind: FindingKind::ReexportCompatModule,
                places: vec![FindingPlace::line(&module.shown, 1)],
                evidence: format!(
                    "`{}` only re-exports symbols from other workspace modules. Migrate callers to import from the defining modules directly, then delete `{}` with explicit confirmation.",
                    module.shown, module.shown
                ),
                symbol: None,
            });
        }
        findings
    }
}

fn public_paths(
    modules: &[ModuleGraphFacts],
    index: &HashMap<&Path, usize>,
) -> BTreeMap<(PathBuf, String), Vec<PublicReexport>> {
    let mut reexports: BTreeMap<(PathBuf, String), Vec<PublicReexport>> = BTreeMap::new();
    for (package_idx, pub_mod) in modules.iter().enumerate() {
        if pub_mod.bindings == Bindings::Dynamic || pub_mod.zone.is_generated_or_vendor() {
            continue;
        }
        let Some(pub_dotted) = pub_mod.module_name.as_deref() else {
            continue;
        };
        let Some(static_all) = pub_mod.exports.static_exports.as_deref() else {
            continue;
        };
        if has_private_segment(pub_dotted) || !pub_mod.entry_points.is_init {
            continue;
        }
        let exported_names: HashSet<_> = static_all.iter().map(String::as_str).collect();
        for imp in &pub_mod.imports {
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
            let Some(origin) = resolve_origin(modules, index, &imp.target, orig_name) else {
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
    caller: &ModuleGraphFacts,
    bound: &str,
    imp_name: &str,
    module: &Path,
) -> bool {
    caller.imports.iter().filter(|i| i.bound == bound).count() != 1
        || caller
            .imports
            .iter()
            .filter(|i| i.target == module && i.name.as_deref() == Some(imp_name))
            .count()
            != 1
        || caller.definitions.iter().any(|d| d.name == bound)
}

/// Follows `from x import name` hops to the module that defines `start_sym`. Every hop must bind
/// the name once, so the chain names one module attribute.
fn resolve_origin(
    modules: &[ModuleGraphFacts],
    index: &HashMap<&Path, usize>,
    start_file: &Path,
    start_sym: &str,
) -> Option<(PathBuf, String)> {
    let mut cur_file = start_file.to_path_buf();
    let mut cur_sym = start_sym.to_owned();
    for _ in 0..4 {
        let module = &modules[*index.get(cur_file.as_path())?];
        if module.bindings == Bindings::Dynamic {
            return None;
        }
        let mut hops = module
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
        cur_file.clone_from(&hop.target);
    }
    None
}
