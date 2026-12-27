//! `untangle/bypassed-package-facade`: production imports that reach past a package's
//! `__init__.py` when it declares a static `__all__`.

use super::ModuleImportGraph;
use crate::{FindingKind, FindingPlace, GraphFinding, Zone};
use std::collections::{BTreeMap, HashMap};

/// One import line that reaches into a package past its facade.
struct Bypass<'m> {
    target: &'m str,
    boundary: &'m str,
    names: Vec<&'m str>,
}

impl ModuleImportGraph<'_> {
    /// Each production import of a module inside another package whose `__init__.py` declares a
    /// non-empty static `__all__`, unless that `__all__` exports the module itself or the path runs
    /// through a private `_` segment. A finding names the deepest facade that exports every imported
    /// name in `symbol`, which the unsafe fix rewrites the import to.
    pub fn bypassed_package_facades(&self) -> Vec<GraphFinding> {
        let modules = self.modules;
        let by_path = &self.index;
        let packages: HashMap<&str, Option<&[String]>> = modules
            .iter()
            .filter(|module| module.entry_points.is_init)
            .filter_map(|module| {
                let name = module.module_name.as_deref()?;
                Some((name, module.exports.static_exports.as_deref()))
            })
            .collect();

        let mut findings = Vec::new();
        for module in modules {
            if module.zone != Zone::Production {
                continue;
            }
            let Some(from) = module.module_name.as_deref() else {
                continue;
            };
            let mut lines: BTreeMap<usize, Bypass<'_>> = BTreeMap::new();
            for import in &module.imports {
                let Some(&target_index) = by_path.get(import.target.as_path()) else {
                    continue;
                };
                let target_module = &modules[target_index];
                if target_module.entry_points.is_init {
                    continue;
                }
                let Some(target) = target_module.module_name.as_deref() else {
                    continue;
                };
                let Some(boundary) = boundary(from, target, &packages) else {
                    continue;
                };
                let bypass = lines.entry(import.line).or_insert_with(|| Bypass {
                    target,
                    boundary,
                    names: Vec::new(),
                });
                if let Some(name) = import.name.as_deref() {
                    bypass.names.push(name);
                }
            }
            for (line, bypass) in lines {
                findings.push(finding(&module.shown, from, line, &bypass, &packages));
            }
        }
        findings
    }
}

/// The outermost package above `target` that does not contain `from`, when its `__all__` is
/// static and non-empty, `target`'s own parent does not export it, and no segment of `target`
/// below that package is private.
fn boundary<'m>(
    from: &str,
    target: &'m str,
    packages: &HashMap<&str, Option<&[String]>>,
) -> Option<&'m str> {
    let boundary = ancestors(target).find(|ancestor| {
        packages.contains_key(ancestor)
            && from != *ancestor
            && !from.starts_with(&format!("{ancestor}."))
    })?;
    let exports = packages.get(boundary).copied().flatten()?;
    if exports.is_empty() {
        return None;
    }
    let below = target.strip_prefix(boundary)?.trim_start_matches('.');
    if below.split('.').any(|segment| segment.starts_with('_')) {
        return None;
    }
    let (parent, stem) = target.rsplit_once('.')?;
    let parent_exports = packages.get(parent).copied().flatten().unwrap_or_default();
    if parent_exports.iter().any(|name| name == stem) {
        return None;
    }
    Some(boundary)
}

/// `a`, `a.b`, `a.b.c` for `a.b.c.d`: every proper dotted prefix, outermost first.
fn ancestors(name: &str) -> impl Iterator<Item = &str> {
    name.match_indices('.').map(move |(at, _)| &name[..at])
}

fn finding(
    shown: &str,
    from: &str,
    line: usize,
    bypass: &Bypass<'_>,
    packages: &HashMap<&str, Option<&[String]>>,
) -> GraphFinding {
    let from_package = from.rsplit_once('.').map_or(from, |(package, _)| package);
    let facade = (!bypass.names.is_empty())
        .then(|| {
            ancestors(bypass.target)
                .filter(|ancestor| {
                    *ancestor == bypass.boundary
                        || ancestor.starts_with(&format!("{}.", bypass.boundary))
                })
                .filter(|ancestor| {
                    packages
                        .get(ancestor)
                        .copied()
                        .flatten()
                        .is_some_and(|exports| {
                            bypass
                                .names
                                .iter()
                                .all(|name| exports.iter().any(|export| export == name))
                        })
                })
                .last()
        })
        .flatten();
    let evidence = match (bypass.names.as_slice(), facade) {
        ([], _) => format!(
            "{from_package} imports module {} past the {} facade, which does not export it.",
            bypass.target, bypass.boundary
        ),
        (names, Some(facade)) => format!(
            "{from_package} imports {} from {}, past the {facade} facade that exports it.",
            names.join(", "),
            bypass.target
        ),
        (names, None) => format!(
            "{from_package} imports {} from {}, past the {} facade, which does not export it.",
            names.join(", "),
            bypass.target,
            bypass.boundary
        ),
    };
    GraphFinding {
        kind: FindingKind::BypassedPackageFacade,
        places: vec![FindingPlace::line(shown, line)],
        evidence,
        symbol: facade.map(str::to_owned),
    }
}
