//! Directed Python module import graph, Tarjan cycle detection, and orphan/facade/single-use checks.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use crate::imports::ImportScope;
use crate::ledger::FindingPlace;

use super::python_facts::{SurveyedModule, is_init_py};
use super::symbol_reach::ProjectSymbolIndex;
use super::zones::{EntryPoints, Zone};
use super::{Finding, UntangleKind};

/// The fewest commits of an imported module before its importer is compared with it. Below
/// this, the history is too short to call the module volatile.
const VOLATILE_COMMITS: usize = 8;
/// Minimum lines before a module with zero importers is flagged as orphaned.
const ORPHANED_MIN_LOC: usize = 10;
/// Maximum importers before a re-export facade is treated as an established public surface.
const FACADE_MAX_IMPORTERS: usize = 20;
/// Minimum lines for a single-use helper module to be flagged as an inlining candidate.
const SINGLE_USE_MIN_LOC: usize = 20;
/// Maximum lines for a single-use helper module to be flagged as an inlining candidate.
const SINGLE_USE_MAX_LOC: usize = 300;

/// One resolved import edge between two surveyed modules for volatility comparison.
pub(super) struct VolatileEdge<'a> {
    pub(super) importer_shown: &'a str,
    pub(super) importer_key: &'a str,
    pub(super) importer_tracked: &'a str,
    pub(super) imported_shown: &'a str,
    pub(super) imported_key: &'a str,
    pub(super) imported_tracked: &'a str,
    pub(super) line: Option<usize>,
}

/// Emits `VolatileImport` findings for edges whose target changed at least twice as often as
/// the importer since the importer's first commit.
pub(super) fn volatile_edges<'a>(
    edges: impl IntoIterator<Item = VolatileEdge<'a>>,
    changes: &HashMap<&str, Vec<usize>>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    for edge in edges {
        let (Some(stable), Some(volatile)) = (
            changes.get(edge.importer_tracked),
            changes.get(edge.imported_tracked),
        ) else {
            continue;
        };
        let Some(&first) = stable.last() else {
            continue;
        };
        let stable_count = stable.len();
        let volatile_count = volatile.iter().filter(|&&commit| commit <= first).count();
        if volatile_count >= VOLATILE_COMMITS && volatile_count >= stable_count * 2 {
            let place = match edge.line {
                Some(line) => FindingPlace::line(edge.importer_shown, line),
                None => FindingPlace::file(edge.importer_shown),
            };
            findings.push(Finding {
                kind: UntangleKind::VolatileImport,
                key: format!("{}\n{}", edge.importer_key, edge.imported_key),
                places: vec![place],
                evidence: format!(
                    "{} changed in {stable_count} {} and imports {}, which changed in {volatile_count} commits in the same time.",
                    edge.importer_shown,
                    if stable_count == 1 {
                        "commit"
                    } else {
                        "commits"
                    },
                    edge.imported_shown
                ),
                weight: volatile_count / stable_count,
            });
        }
    }
    findings
}

/// One resolved import edge between two surveyed Python modules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ModuleImportEdge {
    pub(super) from: usize,
    pub(super) to: usize,
    pub(super) eager: bool,
}

/// Every resolved import edge between surveyed Python modules, noting whether an eager
/// top-level import connects the pair.
pub(super) fn resolve_module_edges(modules: &[SurveyedModule]) -> Vec<ModuleImportEdge> {
    let graph = ModuleImportGraph::new(modules);
    let mut found = Vec::new();
    for (from, targets) in graph.imports.iter().enumerate() {
        for &to in targets.keys() {
            let eager = graph.eager_imports[from].contains_key(&to);
            found.push(ModuleImportEdge { from, to, eager });
        }
    }
    found
}

/// Each import between two tracked modules, as the importer and the imported module.
pub(super) fn tracked_import_pairs(modules: &[SurveyedModule]) -> HashSet<(&str, &str)> {
    let graph = ModuleImportGraph::new(modules);
    let tracked = |module: usize| modules[module].tracked.as_deref();
    (graph.imports.iter().enumerate())
        .flat_map(|(importer, imports)| {
            imports
                .keys()
                .filter_map(move |&imported| Some((tracked(importer)?, tracked(imported)?)))
        })
        .collect()
}

/// Which module imports which, by the index of each in the list of surveyed modules.
pub(super) struct ModuleImportGraph<'m> {
    modules: &'m [SurveyedModule],
    /// For each module, all modules it imports (any scope) with the line of the first import.
    imports: Vec<BTreeMap<usize, usize>>,
    /// For each module, top-level eager imports only, used for runtime import cycle detection.
    eager_imports: Vec<BTreeMap<usize, usize>>,
    /// For each module, the modules that import it across any scope.
    importers: Vec<Vec<usize>>,
}

impl<'m> ModuleImportGraph<'m> {
    /// Builds the directed import adjacency graph for `modules`.
    pub(super) fn new(modules: &'m [SurveyedModule]) -> Self {
        let index: HashMap<&Path, usize> = (modules.iter().enumerate())
            .map(|(nth, module)| (module.file.as_path(), nth))
            .collect();
        let mut imports = Vec::with_capacity(modules.len());
        let mut eager_imports = Vec::with_capacity(modules.len());
        let mut importers = vec![Vec::new(); modules.len()];

        for (nth, module) in modules.iter().enumerate() {
            let mut all_edges = BTreeMap::new();
            let mut eager_edges = BTreeMap::new();
            for import in &module.facts.imports {
                if let Some(&imported) = index.get(import.module.as_path())
                    && imported != nth
                {
                    all_edges.entry(imported).or_insert(import.line);
                    if import.scope == ImportScope::TopLevel {
                        eager_edges.entry(imported).or_insert(import.line);
                    }
                }
            }
            for &imported in all_edges.keys() {
                importers[imported].push(nth);
            }
            imports.push(all_edges);
            eager_imports.push(eager_edges);
        }
        Self {
            modules,
            imports,
            eager_imports,
            importers,
        }
    }

    fn place(&self, module: usize, line: usize) -> FindingPlace {
        FindingPlace::line(&self.modules[module].shown, line)
    }

    fn production_count(&self) -> usize {
        self.modules
            .iter()
            .filter(|module| module.facts.zone == Zone::Production)
            .count()
    }

    /// Each import of a module that changed at least twice as often as its importer, counted
    /// from the first commit of the importer. A test is left out, because it follows the code it
    /// tests, and so is an `__init__.py`, which gives its own modules their public names.
    pub(super) fn volatile(&self, changes: &HashMap<&str, Vec<usize>>) -> Vec<Finding> {
        let mut edges = Vec::new();
        for (importer, imports) in self.imports.iter().enumerate() {
            let module = &self.modules[importer];
            if module.facts.zone == Zone::Test
                || module.facts.zone.is_generated_or_vendor()
                || is_init_py(&module.file)
            {
                continue;
            }
            let Some(caller_tracked) = module.tracked.as_deref() else {
                continue;
            };
            for (&target, &line) in imports {
                let Some(target_tracked) = self.modules[target].tracked.as_deref() else {
                    continue;
                };
                edges.push(VolatileEdge {
                    importer_shown: &module.shown,
                    importer_key: module.key(),
                    importer_tracked: caller_tracked,
                    imported_shown: &self.modules[target].shown,
                    imported_key: self.modules[target].key(),
                    imported_tracked: target_tracked,
                    line: Some(line),
                });
            }
        }
        volatile_edges(edges, changes)
    }

    /// Each group of modules that import one another eagerly at module level, found as the
    /// strongly connected parts of the eager import graph.
    pub(super) fn cycles(&self) -> Vec<Finding> {
        let mut state = Tarjan {
            imports: &self.eager_imports,
            order: vec![None; self.modules.len()],
            low: vec![0; self.modules.len()],
            stack: Vec::new(),
            on_stack: vec![false; self.modules.len()],
            next: 0,
            parts: Vec::new(),
        };
        for module in 0..self.modules.len() {
            if state.order[module].is_none() {
                state.visit(module);
            }
        }
        (state.parts.into_iter())
            .filter(|part| {
                part.len() > 1
                    && !part.iter().all(|&module| {
                        let zone = self.modules[module].facts.zone;
                        zone == Zone::Test || zone.is_generated_or_vendor()
                    })
            })
            .map(|mut part| {
                part.sort_unstable();
                let places = (part.iter())
                    .map(|&module| {
                        let line = (self.eager_imports[module].iter())
                            .find(|(imported, _)| part.contains(imported))
                            .map_or(1, |(_, line)| *line);
                        self.place(module, line)
                    })
                    .collect();
                Finding {
                    kind: UntangleKind::ImportCycle,
                    key: (part.iter().map(|&module| self.modules[module].key()))
                        .collect::<Vec<_>>()
                        .join("\n"),
                    places,
                    evidence: format!(
                        "These {} modules import one another in a circle at load time, so none of them can change alone.",
                        part.len()
                    ),
                    weight: part.len(),
                }
            })
            .collect()
    }

    /// Production modules with zero surveyed importers that are not entry points or public surfaces.
    pub(super) fn orphaned(
        &self,
        entry_points: &EntryPoints,
        project: &ProjectSymbolIndex<'_>,
    ) -> Vec<Finding> {
        if self.production_count() < 2 {
            return Vec::new();
        }
        let mut findings = Vec::new();
        for (nth, module) in self.modules.iter().enumerate() {
            let facts = &module.facts;
            if facts.zone != Zone::Production
                || !self.importers[nth].is_empty()
                || is_init_py(&module.file)
                || facts.loc < ORPHANED_MIN_LOC
                || facts.has_dunder_all
                || facts.has_main_guard
                || facts
                    .module_name
                    .as_deref()
                    .is_some_and(|name| entry_points.contains(name))
                || project.is_dynamically_referenced(nth, module)
            {
                continue;
            }
            findings.push(orphaned_module_finding(
                module.key(),
                &module.shown,
                facts.loc,
                "Python",
            ));
        }
        findings
    }

    /// Pure re-export forwarding modules that add indirection without owning logic.
    pub(super) fn facades(&self) -> Vec<Finding> {
        let mut dir_counts: HashMap<&Path, usize> = HashMap::new();
        for module in self.modules {
            if let Some(dir) = module.file.parent() {
                *dir_counts.entry(dir).or_default() += 1;
            }
        }
        let mut findings = Vec::new();
        for (nth, module) in self.modules.iter().enumerate() {
            let facts = &module.facts;
            let importers = self.importers[nth].len();
            if facts.zone != Zone::Production
                || !facts.is_facade
                || importers > FACADE_MAX_IMPORTERS
            {
                continue;
            }
            if is_init_py(&module.file)
                && module
                    .file
                    .parent()
                    .and_then(|dir| dir_counts.get(dir))
                    .is_some_and(|&count| count > 1)
            {
                continue;
            }
            findings.push(facade_module_finding(
                module.key(),
                &module.shown,
                facts.loc,
                importers,
            ));
        }
        findings
    }

    /// Imports that pull a symbol through a non-`__init__`, non-facade module that merely re-exports it.
    pub(super) fn reexport_hops(&self) -> Vec<Finding> {
        let index: HashMap<&Path, usize> = (self.modules.iter().enumerate())
            .map(|(nth, module)| (module.file.as_path(), nth))
            .collect();
        let mut reexports: Vec<HashMap<&str, usize>> = vec![HashMap::new(); self.modules.len()];
        for (mid_idx, mid) in self.modules.iter().enumerate() {
            let facts = &mid.facts;
            if facts.zone != Zone::Production || is_init_py(&mid.file) || facts.is_facade {
                continue;
            }
            for import in &facts.imports {
                if import.scope != ImportScope::TopLevel || import.name.is_none() {
                    continue;
                }
                if facts.owned_names.contains(&import.bound) {
                    continue;
                }
                if let Some(&origin_idx) = index.get(import.module.as_path())
                    && origin_idx != mid_idx
                {
                    reexports[mid_idx]
                        .entry(import.bound.as_str())
                        .or_insert(origin_idx);
                }
            }
            for (alias, target) in &facts.top_level_aliases {
                if facts.owned_names.contains(alias) {
                    continue;
                }
                if let Some(&origin_idx) = reexports[mid_idx].get(target.as_str()) {
                    reexports[mid_idx]
                        .entry(alias.as_str())
                        .or_insert(origin_idx);
                }
            }
        }
        let mut findings = Vec::new();
        for (caller_idx, caller) in self.modules.iter().enumerate() {
            if caller.facts.zone != Zone::Production {
                continue;
            }
            for import in &caller.facts.imports {
                let Some(symbol) = import.name.as_deref() else {
                    continue;
                };
                let Some(&mid_idx) = index.get(import.module.as_path()) else {
                    continue;
                };
                if mid_idx == caller_idx {
                    continue;
                }
                let Some(&origin_idx) = reexports[mid_idx].get(symbol) else {
                    continue;
                };
                if origin_idx == caller_idx || origin_idx == mid_idx {
                    continue;
                }
                let mid = &self.modules[mid_idx];
                let origin = &self.modules[origin_idx];
                findings.push(Finding {
                    kind: UntangleKind::ReexportHop,
                    key: format!("{}\n{}\n{symbol}", caller.key(), mid.key()),
                    places: vec![
                        FindingPlace::line(&caller.shown, import.line),
                        FindingPlace::file(&mid.shown),
                        FindingPlace::file(&origin.shown),
                    ],
                    evidence: format!(
                        "{} imports `{symbol}` through {}, which does not define it; import it directly from {}.",
                        caller.shown, mid.shown, origin.shown
                    ),
                    weight: 1,
                });
            }
        }
        findings
    }

    /// Production helper modules imported by only one non-test file.
    pub(super) fn single_use(&self, entry_points: &EntryPoints) -> Vec<Finding> {
        if self.production_count() < 2 {
            return Vec::new();
        }
        let mut findings = Vec::new();
        for (nth, module) in self.modules.iter().enumerate() {
            let facts = &module.facts;
            if facts.zone != Zone::Production
                || is_init_py(&module.file)
                || facts.is_facade
                || facts.has_dunder_all
                || facts.has_main_guard
                || facts.loc < SINGLE_USE_MIN_LOC
                || facts.loc > SINGLE_USE_MAX_LOC
                || facts
                    .module_name
                    .as_deref()
                    .is_some_and(|name| entry_points.contains(name))
            {
                continue;
            }
            let [sole_idx] = self.importers[nth].as_slice() else {
                continue;
            };
            let sole = &self.modules[*sole_idx];
            if matches!(sole.facts.zone, Zone::Test | Zone::Script)
                || is_init_py(&sole.file)
                || sole.facts.loc + facts.loc > SINGLE_USE_MAX_LOC
                || self.imports[*sole_idx].len() >= 5
            {
                continue;
            }
            findings.push(single_use_module_finding(
                module.key(),
                &module.shown,
                &sole.shown,
                facts.loc,
            ));
        }
        findings
    }
}

/// Tarjan's search for the strongly connected parts of the import graph.
struct Tarjan<'g> {
    imports: &'g [BTreeMap<usize, usize>],
    order: Vec<Option<usize>>,
    low: Vec<usize>,
    stack: Vec<usize>,
    on_stack: Vec<bool>,
    next: usize,
    parts: Vec<Vec<usize>>,
}

impl Tarjan<'_> {
    fn visit(&mut self, module: usize) {
        let order = self.next;
        self.next += 1;
        self.order[module] = Some(order);
        self.low[module] = order;
        self.stack.push(module);
        self.on_stack[module] = true;
        let imports = self.imports;
        for &imported in imports[module].keys() {
            match self.order[imported] {
                None => {
                    self.visit(imported);
                    self.low[module] = self.low[module].min(self.low[imported]);
                }
                Some(seen) if self.on_stack[imported] => {
                    self.low[module] = self.low[module].min(seen);
                }
                Some(_) => {}
            }
        }
        if self.low[module] == order {
            let mut part = Vec::new();
            while let Some(member) = self.stack.pop() {
                self.on_stack[member] = false;
                part.push(member);
                if member == module {
                    break;
                }
            }
            self.parts.push(part);
        }
    }
}

/// Builds a `VagueModule` finding for a production file whose path name is too generic.
pub(super) fn vague_module_finding(key: &str, shown: &str) -> Finding {
    Finding {
        kind: UntangleKind::VagueModule,
        key: format!("{key}\nvague-module"),
        places: vec![FindingPlace::line(shown, 1)],
        evidence: "This module's name does not say what it holds. Name it after its contents, and split it when the contents have no single name.".to_owned(),
        weight: 1,
    }
}

/// Builds an optional `VolatileEdge` when both caller and target have tracked git paths.
pub(super) fn volatile_edge<'a>(
    caller_shown: &'a str,
    caller_key: &'a str,
    caller_tracked: Option<&'a str>,
    target_shown: &'a str,
    target_key: &'a str,
    target_tracked: Option<&'a str>,
) -> Option<VolatileEdge<'a>> {
    Some(VolatileEdge {
        importer_shown: caller_shown,
        importer_key: caller_key,
        importer_tracked: caller_tracked?,
        imported_shown: target_shown,
        imported_key: target_key,
        imported_tracked: target_tracked?,
        line: None,
    })
}

/// Builds an `ImportCycle` finding from sorted places, optional custom keys, and language label.
pub(super) fn import_cycle_finding(
    prefix: &str,
    keys: Option<&[&str]>,
    language_label: &str,
    places: Vec<FindingPlace>,
) -> Finding {
    let names: Vec<&str> = places.iter().map(|place| place.path.as_str()).collect();
    let key_parts = keys.unwrap_or(&names);
    Finding {
        kind: UntangleKind::ImportCycle,
        key: format!("{prefix}\n{}", key_parts.join("\n")),
        evidence: format!(
            "{language_label} modules form a dependency cycle: {}.",
            names.join(", ")
        ),
        weight: places.len() * 100,
        places,
    }
}

/// Builds an `OrphanedModule` finding for an unimported production file.
pub(super) fn orphaned_module_finding(
    key: &str,
    shown: &str,
    lines: usize,
    language_label: &str,
) -> Finding {
    Finding {
        kind: UntangleKind::OrphanedModule,
        key: key.to_owned(),
        places: vec![FindingPlace::file(shown)],
        evidence: format!("No surveyed {language_label} file imports {shown} ({lines} lines)."),
        weight: lines,
    }
}

/// Builds a `FacadeModule` finding for a pure re-export module with few importers.
pub(super) fn facade_module_finding(
    key: &str,
    shown: &str,
    lines: usize,
    importer_count: usize,
) -> Finding {
    Finding {
        kind: UntangleKind::FacadeModule,
        key: key.to_owned(),
        places: vec![FindingPlace::file(shown)],
        evidence: format!(
            "{shown} only re-exports names from other modules and has {importer_count} {}.",
            if importer_count == 1 {
                "importer"
            } else {
                "importers"
            }
        ),
        weight: lines + (FACADE_MAX_IMPORTERS + 1).saturating_sub(importer_count),
    }
}

/// Builds a `SingleUseModule` finding for a small module imported by only one caller.
pub(super) fn single_use_module_finding(
    key: &str,
    shown: &str,
    sole_shown: &str,
    lines: usize,
) -> Finding {
    Finding {
        kind: UntangleKind::SingleUseModule,
        key: key.to_owned(),
        places: vec![FindingPlace::file(shown), FindingPlace::file(sole_shown)],
        evidence: format!(
            "Only {sole_shown} imports {shown} ({lines} lines), so it may belong in its sole caller."
        ),
        weight: lines,
    }
}
