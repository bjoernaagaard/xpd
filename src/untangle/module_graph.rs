//! Directed Python module import graph, Tarjan cycle detection, and orphan/facade/single-use checks.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use crate::imports::ImportScope;
use crate::repo_tree::FindingPlace;

use super::dependency_cycles::dependency_cycles;
use super::python_facts::{SurveyedModule, is_init_py};
use super::symbol_reach::ProjectSymbolIndex;
use super::{Finding, UntangleKind};
use crate::zones::{EntryPoints, Zone};

/// Minimum lines before a module with zero importers is flagged as orphaned.
pub(super) const ORPHANED_MIN_LOC: usize = 10;
/// Minimum lines for a single-use helper module to be flagged as an inlining candidate.
pub(super) const SINGLE_USE_MIN_LOC: usize = 20;
/// Maximum lines for a single-use helper module to be flagged as an inlining candidate.
pub(super) const SINGLE_USE_MAX_LOC: usize = 300;

/// One resolved import edge between two surveyed modules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ModuleImportEdge {
    pub(super) from: usize,
    pub(super) to: usize,
    pub(super) eager: bool,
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

    /// The surveyed modules this graph links, by index.
    pub(super) fn modules(&self) -> &'m [SurveyedModule] {
        self.modules
    }

    /// The modules that `module` imports in any scope, each with the line of its first import.
    pub(super) fn import_lines(&self, module: usize) -> &BTreeMap<usize, usize> {
        &self.imports[module]
    }

    pub(super) fn imported_indices(&self, module: usize) -> Vec<usize> {
        self.imports[module].keys().copied().collect()
    }

    pub(super) fn importer_indices(&self, module: usize) -> &[usize] {
        &self.importers[module]
    }

    /// Whether `from` can reach `target` through eager or package import edges.
    pub(super) fn reaches(&self, from: usize, target: usize) -> bool {
        if from == target {
            return true;
        }
        let mut visited = vec![false; self.modules.len()];
        let mut queue = std::collections::VecDeque::from([from]);
        visited[from] = true;
        while let Some(node) = queue.pop_front() {
            for &next in self.imports[node].keys() {
                if next == target {
                    return true;
                }
                if !visited[next] {
                    visited[next] = true;
                    queue.push_back(next);
                }
            }
        }
        false
    }

    /// Strongly connected eager import cycles as sorted module index groups.
    pub(super) fn cycle_groups(&self) -> Vec<Vec<usize>> {
        let edges: BTreeSet<(usize, usize)> = self
            .eager_imports
            .iter()
            .enumerate()
            .flat_map(|(from, targets)| targets.keys().map(move |&to| (from, to)))
            .collect();
        dependency_cycles(self.modules.len(), &edges)
            .into_iter()
            .filter(|part| {
                !part.iter().all(|&module| {
                    let zone = self.modules[module].facts.zone;
                    zone == Zone::Test || zone.is_generated_or_vendor()
                })
            })
            .collect()
    }

    /// Each group of modules that import one another eagerly at module level, found as the
    /// strongly connected parts of the eager import graph.
    pub(super) fn cycles(&self) -> Vec<Finding> {
        self.cycle_groups()
            .into_iter()
            .map(|part| {
                let mut places: Vec<FindingPlace> = (part.iter())
                    .map(|&module| {
                        let line = (self.eager_imports[module].iter())
                            .filter(|(imported, _)| part.contains(imported))
                            .map(|(_, line)| *line)
                            .min()
                            .unwrap_or(1);
                        self.place(module, line)
                    })
                    .collect();
                places.sort_by(|a, b| a.path.cmp(&b.path).then_with(|| a.line.cmp(&b.line)));
                Finding {
                    kind: UntangleKind::ImportCycle,
                    places,
                    evidence: format!(
                        "These {} modules import one another in a circle at load time, so none of them can change alone.",
                        part.len()
                    ),
                    symbol: None,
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
            let stem = module.file.file_stem().and_then(|part| part.to_str());
            if facts.zone != Zone::Production
                || !self.importers[nth].is_empty()
                || is_init_py(&module.file)
                || facts.loc < ORPHANED_MIN_LOC
                || facts.has_dunder_all
                || facts.has_main_guard
                || entry_points.is_module_referenced_outside(facts.module_name.as_deref(), stem)
                || project.is_dynamically_referenced(nth, module)
            {
                continue;
            }
            findings.push(orphaned_module_finding(&module.shown, facts.loc, "Python"));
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
            let stem = module.file.file_stem().and_then(|part| part.to_str());
            if facts.zone != Zone::Production
                || is_init_py(&module.file)
                || facts.is_facade
                || facts.has_dunder_all
                || facts.has_main_guard
                || facts.loc < SINGLE_USE_MIN_LOC
                || facts.loc > SINGLE_USE_MAX_LOC
                || entry_points.is_module_referenced_outside(facts.module_name.as_deref(), stem)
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
                &module.shown,
                &sole.shown,
                facts.loc,
            ));
        }
        findings
    }

    /// Production non-`__init__.py` modules whose body only re-exports symbols from other
    /// surveyed workspace modules (plus optional `__all__`, aliases, or `warnings.warn`).
    pub(super) fn reexport_compat_modules(&self, entry_points: &EntryPoints) -> Vec<Finding> {
        let surveyed: std::collections::HashSet<&Path> =
            self.modules.iter().map(|m| m.file.as_path()).collect();
        let mut findings = Vec::new();
        for module in self.modules {
            let facts = &module.facts;
            let file_name = module.file.file_name().and_then(|n| n.to_str());
            let ext = module.file.extension().and_then(|e| e.to_str());
            let stem = module.file.file_stem().and_then(|part| part.to_str());
            let Some(reexport_lines) = facts.compat_reexport_import_lines.as_deref() else {
                continue;
            };
            if facts.zone != Zone::Production
                || is_init_py(&module.file)
                || matches!(file_name, Some("__main__.py" | "conftest.py"))
                || ext == Some("pyi")
                || facts.bindings != super::python_facts::Bindings::Static
                || entry_points.is_module_referenced_outside(facts.module_name.as_deref(), stem)
            {
                continue;
            }
            let all_workspace_imports = !reexport_lines.is_empty()
                && reexport_lines.iter().all(|&line| {
                    facts
                        .imports
                        .iter()
                        .any(|imp| imp.line == line && surveyed.contains(imp.module.as_path()))
                });
            if !all_workspace_imports {
                continue;
            }
            findings.push(Finding {
                kind: UntangleKind::ReexportCompatModule,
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

/// Builds an `ImportCycle` finding from sorted places and language label.
pub(super) fn import_cycle_finding(language_label: &str, places: Vec<FindingPlace>) -> Finding {
    let names: Vec<&str> = places.iter().map(|place| place.path.as_str()).collect();
    Finding {
        kind: UntangleKind::ImportCycle,
        evidence: format!(
            "{language_label} modules form a dependency cycle: {}.",
            names.join(", ")
        ),
        places,
        symbol: None,
    }
}

/// Builds an `OrphanedModule` finding for an unimported production file.
pub(super) fn orphaned_module_finding(shown: &str, lines: usize, language_label: &str) -> Finding {
    Finding {
        kind: UntangleKind::OrphanedModule,
        places: vec![FindingPlace::file(shown)],
        evidence: format!("No surveyed {language_label} file imports {shown} ({lines} lines)."),
        symbol: None,
    }
}

/// Builds a `SingleUseModule` finding for a small module imported by only one caller.
pub(super) fn single_use_module_finding(shown: &str, sole_shown: &str, lines: usize) -> Finding {
    Finding {
        kind: UntangleKind::SingleUseModule,
        places: vec![FindingPlace::file(shown), FindingPlace::file(sole_shown)],
        evidence: format!(
            "Only {sole_shown} imports {shown} ({lines} lines), so it may belong in its sole caller."
        ),
        symbol: None,
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::ModuleImportGraph;
    use crate::syntax;
    use crate::untangle::python_facts::{SurveyedModule, extract_module_facts};

    fn surveyed(entries: &[(&str, &str)]) -> Vec<SurveyedModule> {
        let paths: Vec<PathBuf> = entries
            .iter()
            .map(|(name, _)| PathBuf::from(format!("/proj/{name}")))
            .collect();
        entries
            .iter()
            .zip(&paths)
            .map(|((name, text), file)| {
                let root = syntax::parse(text);
                let facts = extract_module_facts(file, Path::new(name), &root, text, |candidate| {
                    paths.iter().any(|p| p == candidate)
                });
                SurveyedModule {
                    shown: (*name).to_owned(),
                    file: file.clone(),
                    tracked: Some((*name).to_owned()),
                    facts,
                }
            })
            .collect()
    }

    #[test]
    fn cycle_groups_preserve_tarjan_order_and_respect_type_checking_polarity() {
        let ordered = surveyed(&[
            ("a.py", "import b\n"),
            ("b.py", "import a\n"),
            ("c.py", "import d\n"),
            ("d.py", "import c\n"),
        ]);
        let graph = ModuleImportGraph::new(&ordered);
        assert_eq!(graph.cycle_groups(), vec![vec![0, 1], vec![2, 3]]);

        let guarded_positive = surveyed(&[
            (
                "a.py",
                "from typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    from b import y\nx = 1\n",
            ),
            ("b.py", "from a import x\ny = x\n"),
        ]);
        assert!(
            ModuleImportGraph::new(&guarded_positive)
                .cycles()
                .is_empty()
        );

        let guarded_negative = surveyed(&[
            (
                "a.py",
                "from typing import TYPE_CHECKING\nif not TYPE_CHECKING:\n    from b import y\nx = 1\n",
            ),
            ("b.py", "from a import x\ny = x\n"),
        ]);
        let findings = ModuleImportGraph::new(&guarded_negative).cycles();
        assert_eq!(findings.len(), 1);
        let places: Vec<(&str, Option<usize>)> = findings[0]
            .places
            .iter()
            .map(|place| (place.path.as_str(), place.line))
            .collect();
        assert_eq!(places, vec![("a.py", Some(3)), ("b.py", Some(1))]);
    }
}
