//! Import graphs, workspace analyses, and deterministic map snapshots.

mod facade_bypass;
mod forwarders;
mod package_cycles;
mod reexport;
mod symbol_reach;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use petgraph::algo::tarjan_scc;
use petgraph::graph::{DiGraph, NodeIndex};
use petgraph::visit::{Bfs, EdgeFiltered};
use serde::Serialize;

use crate::{
    EntryPoints, FindingKind, FindingPlace, GraphFinding, GraphLanguage, ImportScope,
    ModuleGraphFacts, Zone,
};

pub use symbol_reach::ProjectSymbolIndex;

const ORPHANED_MIN_LOC: usize = 10;
const SINGLE_USE_MIN_LOC: usize = 20;
const SINGLE_USE_MAX_LOC: usize = 300;

/// Components with at least two members, ordered by the lowest node index in each.
pub fn dependency_cycles(node_count: usize, edges: &BTreeSet<(usize, usize)>) -> Vec<Vec<usize>> {
    let mut graph = DiGraph::with_capacity(node_count, edges.len());
    for _ in 0..node_count {
        graph.add_node(());
    }
    for &(from, to) in edges {
        graph.add_edge(NodeIndex::new(from), NodeIndex::new(to), ());
    }
    sorted_cycles(tarjan_scc(&graph))
}

fn sorted_cycles(components: Vec<Vec<NodeIndex>>) -> Vec<Vec<usize>> {
    let mut cycles: Vec<_> = components
        .into_iter()
        .filter(|part| part.len() > 1)
        .map(|part| {
            let mut members: Vec<_> = part.into_iter().map(NodeIndex::index).collect();
            members.sort_unstable();
            members
        })
        .collect();
    cycles.sort_unstable();
    cycles
}

/// Node indices follow the input slice. Adjacency maps retain the first source line for each target.
pub struct ModuleImportGraph<'m> {
    modules: &'m [ModuleGraphFacts],
    index: HashMap<&'m Path, usize>,
    graph: DiGraph<usize, ImportScope>,
    all_imports: Vec<BTreeMap<usize, usize>>,
    eager_imports: Vec<BTreeMap<usize, usize>>,
    importers: Vec<Vec<usize>>,
}

impl<'m> ModuleImportGraph<'m> {
    pub fn new(modules: &'m [ModuleGraphFacts]) -> Self {
        let index: HashMap<_, _> = modules
            .iter()
            .enumerate()
            .map(|(i, module)| (module.file.as_path(), i))
            .collect();
        let mut graph = DiGraph::with_capacity(modules.len(), 0);
        let mut all_imports = vec![BTreeMap::new(); modules.len()];
        let mut eager_imports = vec![BTreeMap::new(); modules.len()];
        let mut importers = vec![Vec::new(); modules.len()];
        for i in 0..modules.len() {
            graph.add_node(i);
        }
        for (from, module) in modules.iter().enumerate() {
            for import in &module.imports {
                if let Some(&to) = index.get(import.target.as_path())
                    && to != from
                {
                    graph.add_edge(NodeIndex::new(from), NodeIndex::new(to), import.scope);
                    record_line(&mut all_imports[from], to, import.line);
                    if import.scope == ImportScope::TopLevel {
                        record_line(&mut eager_imports[from], to, import.line);
                    }
                }
            }
            for &to in all_imports[from].keys() {
                importers[to].push(from);
            }
        }
        Self {
            modules,
            index,
            graph,
            all_imports,
            eager_imports,
            importers,
        }
    }

    pub fn modules(&self) -> &'m [ModuleGraphFacts] {
        self.modules
    }

    pub fn import_lines(&self, module: usize) -> &BTreeMap<usize, usize> {
        &self.all_imports[module]
    }

    pub fn imported_indices(&self, module: usize) -> Vec<usize> {
        self.all_imports[module].keys().copied().collect()
    }

    pub fn importer_indices(&self, module: usize) -> &[usize] {
        &self.importers[module]
    }

    /// Includes deferred and type-only paths when checking whether a new import is safe.
    pub fn reaches(&self, from: usize, target: usize) -> bool {
        let mut bfs = Bfs::new(&self.graph, NodeIndex::new(from));
        while let Some(node) = bfs.next(&self.graph) {
            if node.index() == target {
                return true;
            }
        }
        false
    }

    pub fn cycle_groups(&self) -> Vec<Vec<usize>> {
        let eager =
            EdgeFiltered::from_fn(&self.graph, |edge| *edge.weight() == ImportScope::TopLevel);
        let mut groups = sorted_cycles(tarjan_scc(&eager));
        groups.retain(|group| {
            group.iter().any(|&i| {
                let zone = self.modules[i].zone;
                zone != Zone::Test && !zone.is_generated_or_vendor()
            })
        });
        groups
    }

    pub fn cycles(&self) -> Vec<GraphFinding> {
        self.cycle_findings(None)
    }

    fn cycle_findings(&self, label: Option<&str>) -> Vec<GraphFinding> {
        self.cycle_groups()
            .into_iter()
            .map(|part| self.cycle_finding(&part, label))
            .collect()
    }

    fn cycle_finding(&self, part: &[usize], label: Option<&str>) -> GraphFinding {
        let language = self.modules[part[0]].language;
        let with_lines = label.is_none() && language == GraphLanguage::Python;
        let mut places: Vec<_> = part
            .iter()
            .map(|&i| {
                let shown = &self.modules[i].shown;
                if !with_lines {
                    return FindingPlace::file(shown);
                }
                let line = self.eager_imports[i]
                    .iter()
                    .filter(|(to, _)| part.binary_search(to).is_ok())
                    .map(|(_, line)| *line)
                    .min()
                    .expect("each cycle member has an eager edge");
                FindingPlace::line(shown, line)
            })
            .collect();
        places.sort();
        let evidence = if with_lines {
            format!(
                "These {} modules import one another in a circle at load time, so none of them can change alone.",
                part.len()
            )
        } else if language == GraphLanguage::Go && label.is_none() {
            let mut packages: Vec<_> = part
                .iter()
                .map(|&i| self.modules[i].display_name())
                .collect();
            packages.sort_unstable();
            format!("Go packages form an import cycle: {}.", packages.join(", "))
        } else {
            let label = label.unwrap_or_else(|| language.label());
            let names: Vec<_> = places.iter().map(|place| place.path.as_str()).collect();
            format!(
                "{label} modules form a dependency cycle: {}.",
                names.join(", ")
            )
        };
        GraphFinding {
            kind: FindingKind::ImportCycle,
            places,
            evidence,
            symbol: None,
        }
    }

    fn production_count(&self) -> usize {
        self.modules
            .iter()
            .filter(|module| module.zone == Zone::Production)
            .count()
    }

    pub fn orphaned(
        &self,
        entry_points: &EntryPoints,
        symbols: &ProjectSymbolIndex<'_>,
    ) -> Vec<GraphFinding> {
        self.orphan_findings(entry_points, symbols, None)
    }

    fn orphan_findings(
        &self,
        entry_points: &EntryPoints,
        symbols: &ProjectSymbolIndex<'_>,
        label: Option<&str>,
    ) -> Vec<GraphFinding> {
        let production_count = self.production_count();
        let mut findings = Vec::new();
        for (i, module) in self.modules.iter().enumerate() {
            if !self.importers[i].is_empty()
                || module.suppress_orphan
                || module.is_protected(entry_points)
                || (module.language != GraphLanguage::Rust
                    && (production_count < 2 || module.loc < ORPHANED_MIN_LOC))
                || symbols.is_dynamically_referenced(i, module)
            {
                continue;
            }
            let name = module.display_name();
            let lines = module.loc;
            let evidence = match (label, module.language) {
                (None, GraphLanguage::Rust) => format!(
                    "No surveyed Rust module or parent `mod` file declares or imports `{name}` ({lines} lines)."
                ),
                (None, GraphLanguage::Go) => format!(
                    "No surveyed Go file imports internal package `{name}` ({lines} lines)."
                ),
                _ => format!(
                    "No surveyed {} file imports {} ({lines} lines).",
                    label.unwrap_or_else(|| module.language.label()),
                    module.shown
                ),
            };
            findings.push(GraphFinding {
                kind: FindingKind::OrphanedModule,
                places: vec![FindingPlace::file(&module.shown)],
                evidence,
                symbol: None,
            });
        }
        findings
    }

    pub fn single_use(&self, entry_points: &EntryPoints) -> Vec<GraphFinding> {
        if self.production_count() < 2 {
            return Vec::new();
        }
        let mut findings = Vec::new();
        for (i, module) in self.modules.iter().enumerate() {
            let [caller] = self.importers[i].as_slice() else {
                continue;
            };
            let sole = &self.modules[*caller];
            if module.is_protected(entry_points)
                || module.exports.is_facade
                || !(SINGLE_USE_MIN_LOC..=SINGLE_USE_MAX_LOC).contains(&module.loc)
                || matches!(sole.zone, Zone::Test | Zone::Script)
                || (module.language != GraphLanguage::Python && sole.zone != Zone::Production)
                || sole.entry_points.is_init
                || sole.loc + module.loc > SINGLE_USE_MAX_LOC
                || self.all_imports[*caller].len() >= 5
            {
                continue;
            }
            let evidence = if module.language == GraphLanguage::Go {
                format!(
                    "Only package `{}` imports internal package `{}` ({} lines), so it may belong in its sole caller.",
                    sole.display_name(),
                    module.display_name(),
                    module.loc
                )
            } else {
                format!(
                    "Only {} imports {} ({} lines), so it may belong in its sole caller.",
                    sole.shown, module.shown, module.loc
                )
            };
            findings.push(GraphFinding {
                kind: FindingKind::SingleUseModule,
                places: vec![
                    FindingPlace::file(&module.shown),
                    FindingPlace::file(&sole.shown),
                ],
                evidence,
                symbol: None,
            });
        }
        findings
    }
}

fn record_line(lines: &mut BTreeMap<usize, usize>, target: usize, line: usize) {
    let first = lines.entry(target).or_insert(line);
    *first = (*first).min(line);
}

impl ModuleGraphFacts {
    fn display_name(&self) -> &str {
        self.module_name.as_deref().unwrap_or(&self.shown)
    }

    fn named_outside(&self, entry_points: &EntryPoints) -> bool {
        let stem = self.file.file_stem().and_then(|part| part.to_str());
        entry_points.is_module_referenced_outside(self.module_name.as_deref(), stem)
    }

    fn is_protected(&self, entry_points: &EntryPoints) -> bool {
        self.zone != Zone::Production
            || self.entry_points.is_root
            || self.entry_points.is_entrypoint
            || self.entry_points.is_init
            || self.entry_points.has_main_guard
            || self.exports.has_explicit_all
            || self.named_outside(entry_points)
    }
}

/// File-level cycle findings for backends that supply their own language label.
pub fn generic_cycle_findings(
    modules: &[ModuleGraphFacts],
    language_label: &str,
) -> Vec<GraphFinding> {
    ModuleImportGraph::new(modules).cycle_findings(Some(language_label))
}

/// File-level orphan findings for backends that have already marked external entry points.
pub fn generic_orphan_findings(
    modules: &[ModuleGraphFacts],
    language_label: &str,
) -> Vec<GraphFinding> {
    ModuleImportGraph::new(modules).orphan_findings(
        &EntryPoints::default(),
        &ProjectSymbolIndex::new(modules),
        Some(language_label),
    )
}

/// Analyze one language workspace. JavaScript and TypeScript share a module namespace.
pub fn analyze_modules(
    modules: &[ModuleGraphFacts],
    entry_points: &EntryPoints,
) -> Vec<GraphFinding> {
    let graph = ModuleImportGraph::new(modules);
    let project = ProjectSymbolIndex::new(modules);
    let mut findings = graph.cycles();
    findings.extend(graph.package_cycles());
    findings.extend(graph.bypassed_package_facades());
    findings.extend(graph.orphaned(entry_points, &project));
    findings.extend(graph.single_use(entry_points));
    findings.extend(project.unreferenced(entry_points));
    findings.extend(project.single_use_wrappers(entry_points));
    findings.extend(project.single_use_helpers(entry_points));
    findings.extend(graph.dual_surface_forwarders());
    findings.extend(graph.private_import_reexports());
    findings.extend(graph.intra_package_private_imports());
    findings.extend(graph.dotted_symbol_aliases());
    findings.extend(graph.reexport_compat_modules(entry_points));
    findings.extend(project.colliding_exports());
    findings.extend(project.unread_init_params(entry_points));
    findings
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MapFile {
    pub path: String,
    pub zone: &'static str,
    pub lines: usize,
    pub statements: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
    pub run: bool,
    pub facade: bool,
    pub imports: Vec<String>,
    pub importers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MapSnapshot {
    pub files: Vec<MapFile>,
    pub orphaned: Vec<String>,
    pub single_use: Vec<String>,
    pub cycles: Vec<Vec<String>>,
    /// Clone analysis is supplied separately by the rule layer.
    pub duplicates: Vec<String>,
}

/// Map file paths and cleanup leads in display order, independent of extraction order.
pub fn build_map_snapshot(modules: &[ModuleGraphFacts], entry_points: &EntryPoints) -> MapSnapshot {
    let graph = ModuleImportGraph::new(modules);
    let symbols = ProjectSymbolIndex::new(modules);
    let paths = |indices: &[usize]| {
        let mut paths: Vec<_> = indices.iter().map(|&i| modules[i].shown.clone()).collect();
        paths.sort();
        paths
    };
    let leads = |findings: Vec<GraphFinding>| {
        let mut paths: Vec<_> = findings
            .into_iter()
            .filter_map(|finding| finding.places.into_iter().next().map(|place| place.path))
            .collect();
        paths.sort();
        paths
    };
    let mut files: Vec<_> = modules
        .iter()
        .enumerate()
        .map(|(i, module)| MapFile {
            path: module.shown.clone(),
            zone: module.zone.as_str(),
            lines: module.loc,
            statements: module.statements,
            doc: module.doc.clone(),
            run: module.entry_points.has_main_guard,
            facade: module.exports.is_facade,
            imports: paths(&graph.imported_indices(i)),
            importers: paths(graph.importer_indices(i)),
        })
        .collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let mut cycles: Vec<_> = graph
        .cycle_groups()
        .iter()
        .map(|group| paths(group))
        .collect();
    cycles.sort();
    MapSnapshot {
        files,
        orphaned: leads(graph.orphaned(entry_points, &symbols)),
        single_use: leads(graph.single_use(entry_points)),
        cycles,
        duplicates: Vec::new(),
    }
}
