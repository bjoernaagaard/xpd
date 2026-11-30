//! JavaScript and TypeScript module graph, cycle detection, and surplus/symbol findings.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use crate::javascript::{self, JsBindings};
use crate::ledger::{FindingPlace, Tree, gix_source::Listing};
use crate::syntax::{Node, Root};

use super::javascript_symbols::{
    self, ExportSurface, JsFileFacts, JsZone, is_conventional_entrypoint, is_index_module,
};
use super::{
    Finding, UntangleKind,
    dependency_cycles::dependency_cycles,
    module_graph::{self, ModuleImportEdge, VolatileEdge},
};

const JS_EXTENSIONS: &[&str] = &["ts", "tsx", "js", "jsx", "mts", "mjs", "cts", "cjs"];
/// Minimum lines before a JS/TS module with zero importers is flagged as orphaned.
const ORPHANED_MIN_LOC: usize = 10;
/// Maximum importers before a JS/TS re-export facade is treated as an established public surface.
const FACADE_MAX_IMPORTERS: usize = 20;
/// Minimum lines for a single-use JS/TS helper module to be flagged as an inlining candidate.
const SINGLE_USE_MIN_LOC: usize = 20;
/// Maximum lines for a single-use JS/TS helper module to be flagged as an inlining candidate.
const SINGLE_USE_MAX_LOC: usize = 300;

struct NamedImportSpec {
    source: String,
    imported: String,
    local: String,
    line: usize,
}

struct DirectReexportSpec {
    source: String,
    exported: String,
}

pub(super) struct Module {
    pub(super) shown: String,
    pub(super) tracked: Option<String>,
    pub(super) path: PathBuf,
    pub(super) lines: usize,
    pub(super) facts: JsFileFacts,
    imports: Vec<(String, bool)>,
    named_imports: Vec<NamedImportSpec>,
    direct_reexports: Vec<DirectReexportSpec>,
}

impl Module {
    pub(super) fn read(
        shown: String,
        tracked: Option<String>,
        path: PathBuf,
        text: &str,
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
                Some((source, eager_import(&node)))
            })
            .collect();
        let mut named_imports = Vec::new();
        let mut direct_reexports = Vec::new();
        for child in module.named_children() {
            match child.kind().as_ref() {
                "import_statement" => {
                    let Some(source) = child
                        .field("source")
                        .and_then(|node| javascript::string_literal(&node))
                    else {
                        continue;
                    };
                    let line = child.start_pos().line() + 1;
                    for node in child.dfs() {
                        if node.kind() == "import_specifier"
                            && let Some(name) = node.field("name")
                        {
                            let imported = name.text().into_owned();
                            let local = node.field("alias").map_or_else(
                                || imported.clone(),
                                |alias| alias.text().into_owned(),
                            );
                            named_imports.push(NamedImportSpec {
                                source: source.clone(),
                                imported,
                                local,
                                line,
                            });
                        }
                    }
                }
                "export_statement" => {
                    let Some(source) = child
                        .field("source")
                        .and_then(|node| javascript::string_literal(&node))
                    else {
                        continue;
                    };
                    for node in child.dfs() {
                        if node.kind() == "export_specifier"
                            && let Some(name) = node.field("name")
                        {
                            let exported = node.field("alias").map_or_else(
                                || name.text().into_owned(),
                                |alias| alias.text().into_owned(),
                            );
                            if exported != "default" {
                                direct_reexports.push(DirectReexportSpec {
                                    source: source.clone(),
                                    exported,
                                });
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        let facts = javascript_symbols::extract_facts(&path, text, root);
        Self {
            shown,
            tracked,
            path,
            lines: text.lines().count(),
            facts,
            imports,
            named_imports,
            direct_reexports,
        }
    }

    pub(super) fn key(&self) -> &str {
        self.tracked.as_deref().unwrap_or(&self.shown)
    }
}

struct ResolvedJsGraph {
    edges: Vec<ModuleImportEdge>,
    importers: Vec<Vec<usize>>,
    imports_count: Vec<usize>,
    declared_pkg_entries: HashSet<usize>,
    entrypoints: HashSet<usize>,
    star_reexported: HashSet<usize>,
    opaque_imported: HashSet<usize>,
}

/// Builds the JS/TS module import graph and computes cycle, module-surplus, unreferenced, and
/// pass-through findings.
pub(super) fn module_graph(
    modules: &[Module],
    tree: Tree<'_>,
    listing: &Listing,
    changes: &HashMap<&str, Vec<usize>>,
) -> (Vec<ModuleImportEdge>, Vec<Finding>) {
    if modules.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let index: HashMap<&Path, usize> = modules
        .iter()
        .enumerate()
        .map(|(id, module)| (module.path.as_path(), id))
        .collect();
    let mut tsconfig_cache = HashMap::new();
    let graph = resolve_js_graph(modules, &index, tree, listing, &mut tsconfig_cache);

    let mut findings = cycle_findings(modules, &graph.edges);
    findings.extend(vague_module_findings(modules));
    findings.extend(volatile_findings(modules, &graph.edges, changes));
    findings.extend(orphaned_findings(
        modules,
        &graph.importers,
        &graph.entrypoints,
    ));
    findings.extend(facade_findings(
        modules,
        &graph.importers,
        &graph.declared_pkg_entries,
    ));
    findings.extend(single_use_findings(
        modules,
        &graph.importers,
        &graph.imports_count,
        &graph.entrypoints,
    ));
    findings.extend(reexport_hop_findings(
        modules,
        &graph.entrypoints,
        &index,
        tree,
        listing,
        &mut tsconfig_cache,
    ));
    findings.extend(javascript_symbols::symbol_findings(
        modules,
        &graph.importers,
        &graph.entrypoints,
        &graph.star_reexported,
        &graph.opaque_imported,
    ));

    (graph.edges, findings)
}

fn vague_module_findings(modules: &[Module]) -> Vec<Finding> {
    modules
        .iter()
        .filter(|module| {
            module.facts.zone == JsZone::Production
                && crate::discover::conventions::is_vague_module_path(&module.path)
        })
        .map(|module| Finding {
            kind: UntangleKind::VagueModule,
            key: format!("{}\nvague-module", module.key()),
            places: vec![FindingPlace::line(&module.shown, 1)],
            evidence: "This module's name does not say what it holds. Name it after its contents, and split it when the contents have no single name.".to_owned(),
            weight: 1,
        })
        .collect()
}

fn volatile_findings(
    modules: &[Module],
    edges: &[ModuleImportEdge],
    changes: &HashMap<&str, Vec<usize>>,
) -> Vec<Finding> {
    let volatile_input = edges.iter().filter_map(|edge| {
        let caller = &modules[edge.from];
        let target = &modules[edge.to];
        if caller.facts.zone != JsZone::Production || is_index_module(&caller.path) {
            return None;
        }
        Some(VolatileEdge {
            importer_shown: &caller.shown,
            importer_key: caller.key(),
            importer_tracked: caller.tracked.as_deref()?,
            imported_shown: &target.shown,
            imported_key: target.key(),
            imported_tracked: target.tracked.as_deref()?,
            line: None,
        })
    });
    module_graph::volatile_edges(volatile_input, changes)
}

fn resolve_js_graph(
    modules: &[Module],
    index: &HashMap<&Path, usize>,
    tree: Tree<'_>,
    listing: &Listing,
    tsconfig_cache: &mut HashMap<PathBuf, Option<TsConfig>>,
) -> ResolvedJsGraph {
    let mut pkg_cache = HashMap::new();
    let mut edges_map = BTreeMap::new();
    let mut importers: Vec<Vec<usize>> = vec![Vec::new(); modules.len()];
    let mut imports_count: Vec<usize> = vec![0; modules.len()];
    let mut star_targets: Vec<Vec<usize>> = vec![Vec::new(); modules.len()];
    let mut opaque_imported: HashSet<usize> = HashSet::new();

    for (from, module) in modules.iter().enumerate() {
        let Some(dir) = module.path.parent() else {
            continue;
        };
        let tsconfig = find_tsconfig(dir, tree, listing, tsconfig_cache);
        let mut seen_targets = HashSet::new();
        for (source, eager) in &module.imports {
            if let Some(to) = resolve_specifier(dir, source, tsconfig.as_ref(), index)
                && to != from
            {
                edges_map
                    .entry((from, to))
                    .and_modify(|current| *current |= *eager)
                    .or_insert(*eager);
                if seen_targets.insert(to) {
                    importers[to].push(from);
                }
            }
        }
        imports_count[from] = seen_targets.len();

        for source in &module.facts.exports_all_from {
            if let Some(to) = resolve_specifier(dir, source, tsconfig.as_ref(), index)
                && to != from
            {
                star_targets[from].push(to);
            }
        }
        for source in &module.facts.opaque_namespace_imports {
            if let Some(to) = resolve_specifier(dir, source, tsconfig.as_ref(), index)
                && to != from
            {
                opaque_imported.insert(to);
            }
        }
    }

    let mut declared_pkg_entries = HashSet::new();
    let mut entrypoints = HashSet::new();
    for (idx, module) in modules.iter().enumerate() {
        let is_pkg_entry = module.path.parent().is_some_and(|dir| {
            find_package_entrypoints(dir, tree, listing, &mut pkg_cache)
                .is_some_and(|entries| entries.matches(&module.path))
        });
        if is_pkg_entry {
            declared_pkg_entries.insert(idx);
            entrypoints.insert(idx);
        } else if module.facts.has_shebang || is_conventional_entrypoint(&module.path) {
            entrypoints.insert(idx);
        }
    }

    let mut star_reexported = HashSet::new();
    let mut queue = VecDeque::new();
    for targets in &star_targets {
        for &to in targets {
            if star_reexported.insert(to) {
                queue.push_back(to);
            }
        }
    }
    while let Some(mid) = queue.pop_front() {
        for &to in &star_targets[mid] {
            if star_reexported.insert(to) {
                queue.push_back(to);
            }
        }
    }

    let edges = edges_map
        .into_iter()
        .map(|((from, to), eager)| ModuleImportEdge { from, to, eager })
        .collect();
    ResolvedJsGraph {
        edges,
        importers,
        imports_count,
        declared_pkg_entries,
        entrypoints,
        star_reexported,
        opaque_imported,
    }
}

fn cycle_findings(modules: &[Module], edges: &[ModuleImportEdge]) -> Vec<Finding> {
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

fn orphaned_findings(
    modules: &[Module],
    importers: &[Vec<usize>],
    entrypoints: &HashSet<usize>,
) -> Vec<Finding> {
    let production_count = modules
        .iter()
        .filter(|module| module.facts.zone == JsZone::Production)
        .count();
    if production_count < 2 {
        return Vec::new();
    }
    if modules.iter().any(|module| module.facts.uses_dynamic_glob) {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for (idx, module) in modules.iter().enumerate() {
        if module.facts.zone != JsZone::Production
            || !importers[idx].is_empty()
            || entrypoints.contains(&idx)
            || module.lines < ORPHANED_MIN_LOC
            || module.facts.export_surface == ExportSurface::None
            || is_referenced_by_alias_or_string(idx, module, modules)
        {
            continue;
        }
        findings.push(Finding {
            kind: UntangleKind::OrphanedModule,
            key: module.key().to_owned(),
            places: vec![FindingPlace::file(&module.shown)],
            evidence: format!(
                "No surveyed JavaScript or TypeScript file imports {} ({} lines).",
                module.shown, module.lines
            ),
            weight: module.lines,
        });
    }
    findings
}

fn facade_findings(
    modules: &[Module],
    importers: &[Vec<usize>],
    declared_pkg_entries: &HashSet<usize>,
) -> Vec<Finding> {
    let mut dir_counts: HashMap<&Path, usize> = HashMap::new();
    for module in modules {
        if let Some(dir) = module.path.parent() {
            *dir_counts.entry(dir).or_default() += 1;
        }
    }
    let mut findings = Vec::new();
    for (idx, module) in modules.iter().enumerate() {
        let count = importers[idx].len();
        if module.facts.zone != JsZone::Production
            || module.facts.export_surface != ExportSurface::Facade
            || declared_pkg_entries.contains(&idx)
            || count > FACADE_MAX_IMPORTERS
        {
            continue;
        }
        if is_index_module(&module.path)
            && module
                .path
                .parent()
                .and_then(|dir| dir_counts.get(dir))
                .is_some_and(|&siblings| siblings > 1)
        {
            continue;
        }
        findings.push(Finding {
            kind: UntangleKind::FacadeModule,
            key: module.key().to_owned(),
            places: vec![FindingPlace::file(&module.shown)],
            evidence: format!(
                "{} only re-exports names from other modules and has {} {}.",
                module.shown,
                count,
                if count == 1 { "importer" } else { "importers" }
            ),
            weight: module.lines + (FACADE_MAX_IMPORTERS + 1).saturating_sub(count),
        });
    }
    findings
}

fn single_use_findings(
    modules: &[Module],
    importers: &[Vec<usize>],
    imports_count: &[usize],
    entrypoints: &HashSet<usize>,
) -> Vec<Finding> {
    let production_count = modules
        .iter()
        .filter(|module| module.facts.zone == JsZone::Production)
        .count();
    if production_count < 2 {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for (idx, module) in modules.iter().enumerate() {
        if module.facts.zone != JsZone::Production
            || entrypoints.contains(&idx)
            || module.facts.export_surface == ExportSurface::Facade
            || module.lines < SINGLE_USE_MIN_LOC
            || module.lines > SINGLE_USE_MAX_LOC
            || is_referenced_by_alias_or_string(idx, module, modules)
        {
            continue;
        }
        let [sole_idx] = importers[idx].as_slice() else {
            continue;
        };
        let sole = &modules[*sole_idx];
        if sole.facts.zone != JsZone::Production
            || is_index_module(&sole.path)
            || sole.lines + module.lines > SINGLE_USE_MAX_LOC
            || imports_count[*sole_idx] >= 5
        {
            continue;
        }
        findings.push(Finding {
            kind: UntangleKind::SingleUseModule,
            key: module.key().to_owned(),
            places: vec![
                FindingPlace::file(&module.shown),
                FindingPlace::file(&sole.shown),
            ],
            evidence: format!(
                "Only {} imports {} ({} lines), so it may belong in its sole caller.",
                sole.shown, module.shown, module.lines
            ),
            weight: module.lines,
        });
    }
    findings
}

fn reexport_hop_findings(
    modules: &[Module],
    entrypoints: &HashSet<usize>,
    index: &HashMap<&Path, usize>,
    tree: Tree<'_>,
    listing: &Listing,
    tsconfig_cache: &mut HashMap<PathBuf, Option<TsConfig>>,
) -> Vec<Finding> {
    let mut reexports: Vec<HashMap<&str, usize>> = vec![HashMap::new(); modules.len()];
    for (mid_idx, mid) in modules.iter().enumerate() {
        if mid.facts.zone != JsZone::Production
            || entrypoints.contains(&mid_idx)
            || is_index_module(&mid.path)
            || mid.facts.export_surface == ExportSurface::Facade
        {
            continue;
        }
        let Some(dir) = mid.path.parent() else {
            continue;
        };
        let tsconfig = find_tsconfig(dir, tree, listing, tsconfig_cache);

        for spec in &mid.direct_reexports {
            if mid.facts.owned_names.contains(&spec.exported) {
                continue;
            }
            if let Some(origin_idx) = resolve_specifier(dir, &spec.source, tsconfig.as_ref(), index)
                && origin_idx != mid_idx
            {
                reexports[mid_idx]
                    .entry(spec.exported.as_str())
                    .or_insert(origin_idx);
            }
        }

        if !mid.facts.reexports_from_imports.is_empty() {
            let mut imported_origin: HashMap<&str, usize> = HashMap::new();
            for spec in &mid.named_imports {
                if let Some(origin_idx) =
                    resolve_specifier(dir, &spec.source, tsconfig.as_ref(), index)
                    && origin_idx != mid_idx
                {
                    imported_origin
                        .entry(spec.local.as_str())
                        .or_insert(origin_idx);
                }
            }
            for (exported, local) in &mid.facts.reexports_from_imports {
                if mid.facts.owned_names.contains(exported) {
                    continue;
                }
                if let Some(&origin_idx) = imported_origin.get(local.as_str()) {
                    reexports[mid_idx]
                        .entry(exported.as_str())
                        .or_insert(origin_idx);
                }
            }
        }
    }

    let mut findings = Vec::new();
    let mut seen = HashSet::new();
    for (caller_idx, caller) in modules.iter().enumerate() {
        if caller.facts.zone != JsZone::Production || is_index_module(&caller.path) {
            continue;
        }
        let Some(dir) = caller.path.parent() else {
            continue;
        };
        let tsconfig = find_tsconfig(dir, tree, listing, tsconfig_cache);
        for spec in &caller.named_imports {
            let Some(mid_idx) = resolve_specifier(dir, &spec.source, tsconfig.as_ref(), index)
            else {
                continue;
            };
            if mid_idx == caller_idx {
                continue;
            }
            let Some(&origin_idx) = reexports[mid_idx].get(spec.imported.as_str()) else {
                continue;
            };
            if origin_idx == caller_idx || origin_idx == mid_idx {
                continue;
            }
            let mid = &modules[mid_idx];
            let origin = &modules[origin_idx];
            let key = format!("{}\n{}\n{}", caller.key(), mid.key(), spec.imported);
            if !seen.insert(key.clone()) {
                continue;
            }
            findings.push(Finding {
                kind: UntangleKind::ReexportHop,
                key,
                places: vec![
                    FindingPlace::line(&caller.shown, spec.line),
                    FindingPlace::file(&mid.shown),
                    FindingPlace::file(&origin.shown),
                ],
                evidence: format!(
                    "{} imports `{}` through {}, which does not define it; import it directly from {}.",
                    caller.shown, spec.imported, mid.shown, origin.shown
                ),
                weight: 1,
            });
        }
    }
    findings
}

/// Checks whether another surveyed JS/TS module references `module` through an unresolved
/// non-relative path alias (e.g. Vite/Webpack alias) or a quoted path string.
fn is_referenced_by_alias_or_string(idx: usize, module: &Module, modules: &[Module]) -> bool {
    let Some(stem) = module.path.file_stem().and_then(|part| part.to_str()) else {
        return false;
    };
    let parent_name = module
        .path
        .parent()
        .and_then(|dir| dir.file_name())
        .and_then(|part| part.to_str());
    let suffix_with_parent = parent_name.map(|parent| format!("{parent}/{stem}"));
    let slash_stem = format!("/{stem}");

    for (other_idx, other) in modules.iter().enumerate() {
        if other_idx == idx {
            continue;
        }
        for (source, _) in &other.imports {
            if source.starts_with("./") || source.starts_with("../") {
                continue;
            }
            let normalized = strip_js_extension(source);
            if let Some(ref pair) = suffix_with_parent
                && (normalized == pair.as_str() || normalized.ends_with(&format!("/{pair}")))
            {
                return true;
            }
            if normalized.ends_with(&slash_stem)
                && (source.starts_with('@') || source.starts_with('~') || source.starts_with('#'))
            {
                return true;
            }
        }
        for literal in &other.facts.quoted {
            if let Some(ref pair) = suffix_with_parent
                && literal.contains(pair.as_str())
            {
                return true;
            }
        }
    }
    false
}

fn strip_js_extension(specifier: &str) -> &str {
    for ext in JS_EXTENSIONS {
        let dotted = format!(".{ext}");
        if let Some(stripped) = specifier.strip_suffix(&dotted) {
            return stripped;
        }
    }
    specifier
}

#[derive(Clone)]
struct TsConfig {
    base_dir: PathBuf,
    has_base_url: bool,
    paths: Vec<(String, Vec<String>)>,
}

fn find_tsconfig(
    directory: &Path,
    tree: Tree<'_>,
    listing: &Listing,
    cache: &mut HashMap<PathBuf, Option<TsConfig>>,
) -> Option<TsConfig> {
    for dir in directory
        .ancestors()
        .take_while(|dir| tree.top.is_none_or(|top| dir.starts_with(top)))
    {
        if let Some(cached) = cache.get(dir) {
            if cached.is_some() {
                return cached.clone();
            }
            continue;
        }
        let parsed = ["tsconfig.json", "jsconfig.json"]
            .iter()
            .find_map(|filename| {
                let text = listing.text_at_absolute_path(&dir.join(filename))?;
                parse_tsconfig(dir, &text)
            });
        cache.insert(dir.to_path_buf(), parsed.clone());
        if parsed.is_some() {
            return parsed;
        }
    }
    None
}

fn parse_tsconfig(dir: &Path, text: &str) -> Option<TsConfig> {
    let cleaned = strip_jsonc(text);
    let value: Value = serde_json::from_str(&cleaned).ok()?;
    let options = value.get("compilerOptions")?.as_object()?;
    let base_url = options.get("baseUrl").and_then(Value::as_str);
    let base_dir = base_url.map_or_else(
        || dir.to_path_buf(),
        |base| normalized_path(&dir.join(base)),
    );
    let mut paths = Vec::new();
    if let Some(map) = options.get("paths").and_then(Value::as_object) {
        for (pattern, targets) in map {
            let Some(arr) = targets.as_array() else {
                continue;
            };
            let list: Vec<String> = arr
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            if !list.is_empty() {
                paths.push((pattern.clone(), list));
            }
        }
    }
    if base_url.is_none() && paths.is_empty() {
        return None;
    }
    Some(TsConfig {
        base_dir,
        has_base_url: base_url.is_some(),
        paths,
    })
}

/// Strips `//` comments, `/* ... */` comments, and trailing commas from JSONC (`tsconfig.json`).
fn strip_jsonc(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut no_comments = String::with_capacity(input.len());
    let mut i = 0;
    let mut in_string = false;
    while i < bytes.len() {
        if in_string {
            let ch = input[i..].chars().next().unwrap_or('\0');
            no_comments.push(ch);
            if ch == '\\' && i + 1 < bytes.len() {
                i += ch.len_utf8();
                let next = input[i..].chars().next().unwrap_or('\0');
                no_comments.push(next);
                i += next.len_utf8();
                continue;
            }
            if ch == '"' {
                in_string = false;
            }
            i += ch.len_utf8();
            continue;
        }
        if bytes[i] == b'"' {
            in_string = true;
            no_comments.push('"');
            i += 1;
        } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
        } else {
            let ch = input[i..].chars().next().unwrap_or('\0');
            no_comments.push(ch);
            i += ch.len_utf8();
        }
    }
    let chars: Vec<char> = no_comments.chars().collect();
    let mut out = String::with_capacity(no_comments.len());
    let mut idx = 0;
    let mut inside = false;
    while idx < chars.len() {
        let ch = chars[idx];
        if inside {
            out.push(ch);
            if ch == '\\' && idx + 1 < chars.len() {
                idx += 1;
                out.push(chars[idx]);
            } else if ch == '"' {
                inside = false;
            }
            idx += 1;
            continue;
        }
        if ch == '"' {
            inside = true;
            out.push(ch);
            idx += 1;
            continue;
        }
        if ch == ',' {
            let mut look = idx + 1;
            while look < chars.len() && chars[look].is_whitespace() {
                look += 1;
            }
            if look < chars.len() && matches!(chars[look], '}' | ']') {
                idx += 1;
                continue;
            }
        }
        out.push(ch);
        idx += 1;
    }
    out
}

#[derive(Clone, Default)]
struct PackageEntrypoints {
    exact_paths: HashSet<PathBuf>,
    mapped_stems: HashSet<PathBuf>,
}

impl PackageEntrypoints {
    fn matches(&self, path: &Path) -> bool {
        if self.exact_paths.contains(path) {
            return true;
        }
        let without_ext = path.with_extension("");
        self.mapped_stems.contains(&without_ext)
    }
}

fn find_package_entrypoints(
    directory: &Path,
    tree: Tree<'_>,
    listing: &Listing,
    cache: &mut HashMap<PathBuf, Option<PackageEntrypoints>>,
) -> Option<PackageEntrypoints> {
    for dir in directory
        .ancestors()
        .take_while(|dir| tree.top.is_none_or(|top| dir.starts_with(top)))
    {
        if let Some(cached) = cache.get(dir) {
            if cached.is_some() {
                return cached.clone();
            }
            continue;
        }
        let parsed = listing
            .text_at_absolute_path(&dir.join("package.json"))
            .and_then(|text| parse_package_entrypoints(dir, &text));
        cache.insert(dir.to_path_buf(), parsed.clone());
        if parsed.is_some() {
            return parsed;
        }
    }
    None
}

fn parse_package_entrypoints(dir: &Path, text: &str) -> Option<PackageEntrypoints> {
    let value: Value = serde_json::from_str(text).ok()?;
    let obj = value.as_object()?;
    let mut raw_paths = Vec::new();
    for field in [
        "main", "module", "types", "typings", "browser", "source", "bin", "exports",
    ] {
        if let Some(val) = obj.get(field) {
            collect_json_strings(val, &mut raw_paths);
        }
    }
    if raw_paths.is_empty() {
        return None;
    }
    let mut entries = PackageEntrypoints::default();
    for raw in raw_paths {
        let trimmed = raw.trim().trim_start_matches("./");
        if trimmed.is_empty() || trimmed.contains('*') {
            continue;
        }
        let joined = normalized_path(&dir.join(trimmed));
        entries.exact_paths.insert(joined.clone());
        entries.mapped_stems.insert(joined.with_extension(""));
        for build_prefix in ["dist/", "build/", "lib/", "out/"] {
            if let Some(rest) = trimmed.strip_prefix(build_prefix) {
                let src_candidate = normalized_path(&dir.join("src").join(rest));
                entries
                    .mapped_stems
                    .insert(src_candidate.with_extension(""));
                let root_candidate = normalized_path(&dir.join(rest));
                entries
                    .mapped_stems
                    .insert(root_candidate.with_extension(""));
            }
        }
    }
    Some(entries)
}

fn collect_json_strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) => out.push(text.clone()),
        Value::Array(items) => {
            for item in items {
                collect_json_strings(item, out);
            }
        }
        Value::Object(map) => {
            for val in map.values() {
                collect_json_strings(val, out);
            }
        }
        _ => {}
    }
}

fn resolve_specifier(
    from_dir: &Path,
    source: &str,
    tsconfig: Option<&TsConfig>,
    index: &HashMap<&Path, usize>,
) -> Option<usize> {
    if source.starts_with("./") || source.starts_with("../") {
        let base = normalized_path(&from_dir.join(source));
        return resolve_module(&base, index);
    }
    let tsconfig = tsconfig?;
    for (pattern, targets) in &tsconfig.paths {
        if let Some(wildcard) = match_tsconfig_pattern(pattern, source) {
            for target in targets {
                let replaced = target.replace('*', wildcard);
                let base = normalized_path(&tsconfig.base_dir.join(replaced));
                if let Some(hit) = resolve_module(&base, index) {
                    return Some(hit);
                }
            }
        }
    }
    if tsconfig.has_base_url {
        let base = normalized_path(&tsconfig.base_dir.join(source));
        return resolve_module(&base, index);
    }
    None
}

fn match_tsconfig_pattern<'a>(pattern: &str, source: &'a str) -> Option<&'a str> {
    if let Some((prefix, suffix)) = pattern.split_once('*') {
        let rest = source.strip_prefix(prefix)?;
        rest.strip_suffix(suffix)
    } else if pattern == source {
        Some("")
    } else {
        None
    }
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
