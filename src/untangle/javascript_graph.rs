//! JavaScript and TypeScript module graph, cycle detection, and surplus/symbol findings.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::javascript::{self, JsBindings};
use crate::repo_tree::{FindingPlace, Tree};
use crate::syntax::{Node, Root};

use super::javascript_symbols::{
    self, ExportSurface, JsFileFacts, JsZone, is_conventional_entrypoint, is_index_module,
};
use super::{
    Finding,
    dependency_cycles::dependency_cycles,
    module_graph::{
        self, ModuleImportEdge, ORPHANED_MIN_LOC, SINGLE_USE_MAX_LOC, SINGLE_USE_MIN_LOC,
    },
};

const JS_EXTENSIONS: &[&str] = &["ts", "tsx", "js", "jsx", "mts", "mjs", "cts", "cjs"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Module {
    pub(super) shown: String,
    pub(super) tracked: Option<String>,
    pub(super) path: PathBuf,
    pub(super) lines: usize,
    pub(super) facts: JsFileFacts,
    imports: Vec<(String, bool)>,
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
        let facts = javascript_symbols::extract_facts(&path, text, root);
        Self {
            shown,
            tracked,
            path,
            lines: text.lines().count(),
            facts,
            imports,
        }
    }
}

struct ResolvedJsGraph {
    edges: Vec<ModuleImportEdge>,
    importers: Vec<Vec<usize>>,
    imports_count: Vec<usize>,
    entrypoints: HashSet<usize>,
    star_reexported: HashSet<usize>,
    opaque_imported: HashSet<usize>,
}

/// Builds the JS/TS module import graph and computes cycle, module-surplus and unreferenced
/// findings.
pub(super) fn module_graph(
    modules: &[Module],
    tree: Tree<'_>,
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
    let graph = resolve_js_graph(modules, &index, tree, &mut tsconfig_cache);

    let mut findings = cycle_findings(modules, &graph.edges);
    findings.extend(orphaned_findings(
        modules,
        &graph.importers,
        &graph.entrypoints,
    ));
    findings.extend(single_use_findings(
        modules,
        &graph.importers,
        &graph.imports_count,
        &graph.entrypoints,
    ));
    findings.extend(javascript_symbols::symbol_findings(
        modules,
        &graph.importers,
        &graph.entrypoints,
        &graph.star_reexported,
        &graph.opaque_imported,
        tree,
    ));

    (graph.edges, findings)
}

fn resolve_js_graph(
    modules: &[Module],
    index: &HashMap<&Path, usize>,
    tree: Tree<'_>,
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
        let tsconfig = find_tsconfig(dir, tree, tsconfig_cache);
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

    let mut entrypoints = HashSet::new();
    for (idx, module) in modules.iter().enumerate() {
        let is_pkg_entry = module.path.parent().is_some_and(|dir| {
            find_package_entrypoints(dir, tree, &mut pkg_cache)
                .is_some_and(|entries| entries.matches(&module.path))
        });
        if is_pkg_entry || module.facts.has_shebang || is_conventional_entrypoint(&module.path) {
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
            let mut places: Vec<_> = cycle
                .iter()
                .map(|&index| FindingPlace::file(&modules[index].shown))
                .collect();
            places.sort();
            module_graph::import_cycle_finding("JavaScript or TypeScript", places)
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
        findings.push(module_graph::orphaned_module_finding(
            &module.shown,
            module.lines,
            "JavaScript or TypeScript",
        ));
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
        findings.push(module_graph::single_use_module_finding(
            &module.shown,
            &sole.shown,
            module.lines,
        ));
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

/// The module resolution options of a `tsconfig.json` and of the files it extends.
#[derive(Clone, Default)]
struct TsConfig {
    base_url: Option<PathBuf>,
    paths: Vec<PathMapping>,
}

/// One entry of `compilerOptions.paths`.
#[derive(Clone)]
struct PathMapping {
    pattern: String,
    /// The folder of the file that declares the entry. `targets` start here without a `baseUrl`.
    config_dir: PathBuf,
    targets: Vec<String>,
}

impl TsConfig {
    /// Puts the options of `over` above these. An entry of `paths` replaces one with the same
    /// pattern, and new entries come first.
    fn overlay(&mut self, over: Self) {
        self.paths
            .retain(|old| over.paths.iter().all(|new| new.pattern != old.pattern));
        self.paths.splice(..0, over.paths);
        if over.base_url.is_some() {
            self.base_url = over.base_url;
        }
    }

    /// The folder that the targets of `mapping` start from. As in TypeScript, a `baseUrl` applies
    /// to every entry, also when another file of the chain sets it.
    fn target_dir<'a>(&'a self, mapping: &'a PathMapping) -> &'a Path {
        self.base_url.as_deref().unwrap_or(&mapping.config_dir)
    }
}

fn find_tsconfig(
    directory: &Path,
    tree: Tree<'_>,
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
                let config = read_tsconfig(&dir.join(filename), &mut HashSet::new())?;
                (config.base_url.is_some() || !config.paths.is_empty()).then_some(config)
            });
        cache.insert(dir.to_path_buf(), parsed.clone());
        if parsed.is_some() {
            return parsed;
        }
    }
    None
}

/// Reads the file at `path` and the files it extends. `open` holds the files that are being read,
/// so that files that extend one another end.
fn read_tsconfig(path: &Path, open: &mut HashSet<PathBuf>) -> Option<TsConfig> {
    let path = normalized_path(path);
    let text = std::fs::read_to_string(&path).ok()?;
    let value: Value = serde_json::from_str(&strip_jsonc(&text)).ok()?;
    let dir = path.parent()?.to_path_buf();
    if !open.insert(path.clone()) {
        return None;
    }
    let mut config = TsConfig::default();
    let parents = match value.get("extends") {
        Some(Value::Array(parents)) => parents.as_slice(),
        Some(parent) => std::slice::from_ref(parent),
        None => &[],
    };
    for parent in parents.iter().filter_map(Value::as_str) {
        if let Some(parent) = extended_tsconfig(&dir, parent)
            && let Some(parent) = read_tsconfig(&parent, open)
        {
            config.overlay(parent);
        }
    }
    open.remove(&path);
    config.overlay(own_tsconfig_options(&dir, &value));
    Some(config)
}

/// The file that `extends` names from a config in `dir`. `None` for a config of an npm package.
fn extended_tsconfig(dir: &Path, extends: &str) -> Option<PathBuf> {
    if !extends.starts_with('.') && !Path::new(extends).is_absolute() {
        return None;
    }
    let named = normalized_path(&dir.join(extends));
    let mut with_extension = named.clone().into_os_string();
    with_extension.push(".json");
    [
        named.clone(),
        PathBuf::from(with_extension),
        named.join("tsconfig.json"),
    ]
    .into_iter()
    .find(|candidate| candidate.is_file())
}

fn own_tsconfig_options(dir: &Path, config: &Value) -> TsConfig {
    let options = config.get("compilerOptions");
    let option = |name: &str| options.and_then(|options| options.get(name));
    let mut paths = Vec::new();
    if let Some(map) = option("paths").and_then(Value::as_object) {
        for (pattern, targets) in map {
            let Some(arr) = targets.as_array() else {
                continue;
            };
            let targets: Vec<String> = arr
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            if !targets.is_empty() {
                paths.push(PathMapping {
                    pattern: pattern.clone(),
                    config_dir: dir.to_path_buf(),
                    targets,
                });
            }
        }
    }
    TsConfig {
        base_url: option("baseUrl")
            .and_then(Value::as_str)
            .map(|base| normalized_path(&dir.join(base))),
        paths,
    }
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
        let parsed = std::fs::read_to_string(dir.join("package.json"))
            .ok()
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
    for mapping in &tsconfig.paths {
        if let Some(wildcard) = match_tsconfig_pattern(&mapping.pattern, source) {
            for target in &mapping.targets {
                let replaced = target.replace('*', wildcard);
                let base = normalized_path(&tsconfig.target_dir(mapping).join(replaced));
                if let Some(hit) = resolve_module(&base, index) {
                    return Some(hit);
                }
            }
        }
    }
    let base_url = tsconfig.base_url.as_deref()?;
    resolve_module(&normalized_path(&base_url.join(source)), index)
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

/// `path` without `.` and `..` parts, read as text so that symbolic links stay as they are.
pub(crate) fn normalized_path(path: &Path) -> PathBuf {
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
