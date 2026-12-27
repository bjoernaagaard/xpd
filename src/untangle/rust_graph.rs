//! Rust `mod` and `use` dependency graph extraction for the `untangle` rules and `xpd map`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use ast_grep_language::SupportLang;
use serde::{Deserialize, Serialize};

use crate::repo_tree::gix_source::Listing;
use crate::repo_tree::{FindingPlace, Tree};
use crate::syntax::{self, Node};

use super::dependency_cycles::dependency_cycles;
use super::module_graph;
use super::{Finding, UntangleKind, normalized_path};

/// One surveyed Rust module node.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct RustModule {
    pub(super) shown: String,
    pub(super) file: PathBuf,
    pub(super) module_path: String,
    target_dir: PathBuf,
    pub(super) loc: usize,
    pub(super) is_root: bool,
    pub(super) declared_mods: Vec<DeclaredMod>,
    pub(super) used_paths: Vec<UsedPath>,
}

/// One external `mod name;` declaration, optionally carrying a `#[path = "..."]` override.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct DeclaredMod {
    pub(super) scope_path: String,
    pub(super) name: String,
    pub(super) explicit_path: Option<String>,
    /// Whether only a test build compiles the declaration.
    pub(super) cfg_test: bool,
}

/// One path that a `use` declaration names, relative to the module that holds the declaration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct UsedPath {
    /// The module of the declaration, which is an inline `mod` when one encloses it.
    pub(super) scope_path: String,
    pub(super) path: String,
    /// Whether only a test build compiles the declaration.
    pub(super) cfg_test: bool,
}

/// Extracted Rust module graph for the `untangle` rules.
#[derive(Debug)]
pub(super) struct RustGraph {
    pub(super) modules: Vec<RustModule>,
    pub(super) cycle_sccs: Vec<Vec<usize>>,
    pub(super) orphan_nodes: BTreeSet<usize>,
}

/// Builds a Rust `mod` and `use` graph from pre-extracted [`RustModule`] facts.
pub(super) fn build_rust_graph_from_modules(modules: Vec<RustModule>) -> RustGraph {
    if modules.is_empty() {
        return RustGraph {
            modules: Vec::new(),
            cycle_sccs: Vec::new(),
            orphan_nodes: BTreeSet::new(),
        };
    }

    let mut target_modules = HashMap::<&Path, HashMap<&str, usize>>::new();
    for (idx, module) in modules.iter().enumerate() {
        target_modules
            .entry(&module.target_dir)
            .or_default()
            .entry(&module.module_path)
            .or_insert(idx);
    }
    let by_file: HashMap<PathBuf, usize> = modules
        .iter()
        .enumerate()
        .map(|(idx, module)| (module.file.clone(), idx))
        .collect();

    let (runtime_edges, referenced) = resolve_graph_edges(&modules, &target_modules, &by_file);
    let externally_declared =
        collect_external_parent_declarations(&modules, &target_modules, &by_file);

    let cycle_sccs = dependency_cycles(modules.len(), &runtime_edges);
    let orphan_nodes: BTreeSet<usize> = modules
        .iter()
        .enumerate()
        .filter(|(idx, module)| {
            !module.is_root && !referenced.contains(idx) && !externally_declared.contains(idx)
        })
        .map(|(idx, _)| idx)
        .collect();

    RustGraph {
        modules,
        cycle_sccs,
        orphan_nodes,
    }
}

/// Extracts [`RustModule`] facts from an already-parsed Rust syntax tree.
pub(super) fn read_rust_module(
    shown: String,
    file: PathBuf,
    text: &str,
    parsed: &syntax::Root,
    tree: Tree<'_>,
    listing: &Listing,
) -> Option<RustModule> {
    let directory = file.parent()?;
    let target_dir = rust_target_dir(directory, tree, listing);
    let relative = file.strip_prefix(&target_dir).unwrap_or(&file);
    let (module_path, is_root) = rust_module_path(&relative.to_string_lossy());
    let mut declared_mods = Vec::new();
    let mut used_paths = Vec::new();
    collect_items(
        &parsed.root(),
        &module_path,
        false,
        &mut declared_mods,
        &mut used_paths,
    );
    Some(RustModule {
        shown,
        file,
        module_path,
        target_dir,
        loc: text.lines().count(),
        is_root,
        declared_mods,
        used_paths,
    })
}

/// Converts Rust cycles and orphaned modules in `graph` into untangle findings.
pub(super) fn rust_findings(graph: &RustGraph) -> Vec<Finding> {
    let mut findings = Vec::new();
    for scc in &graph.cycle_sccs {
        let mut places: Vec<FindingPlace> = scc
            .iter()
            .map(|&idx| FindingPlace::file(&graph.modules[idx].shown))
            .collect();
        places.sort();
        findings.push(module_graph::import_cycle_finding("Rust", places));
    }
    for &idx in &graph.orphan_nodes {
        let module = &graph.modules[idx];
        findings.push(Finding {
            kind: UntangleKind::OrphanedModule,
            places: vec![FindingPlace::file(&module.shown)],
            evidence: format!(
                "No surveyed Rust module or parent `mod` file declares or imports `{}` ({} lines).",
                module.module_path, module.loc
            ),
            symbol: None,
        });
    }
    findings
}

/// The dependencies between `modules`, and the modules that another one declares or uses. Code
/// that only a test build compiles keeps a module referenced, but adds no dependency: the build
/// that the other modules depend on does not hold it.
fn resolve_graph_edges(
    modules: &[RustModule],
    target_modules: &HashMap<&Path, HashMap<&str, usize>>,
    by_file: &HashMap<PathBuf, usize>,
) -> (BTreeSet<(usize, usize)>, BTreeSet<usize>) {
    let mut runtime_edges = BTreeSet::new();
    let mut referenced = BTreeSet::new();

    for (from_idx, module) in modules.iter().enumerate() {
        let by_module = &target_modules[module.target_dir.as_path()];
        let declared = module.declared_mods.iter().filter_map(|declared| {
            let to_idx = resolve_declared_mod_target(&module.file, declared, by_module, by_file)?;
            Some((to_idx, declared.cfg_test))
        });
        let used = module.used_paths.iter().filter_map(|used| {
            let to_idx = resolve_use_target(used, by_module)?;
            (!is_ancestor(&modules[to_idx].module_path, &module.module_path))
                .then_some((to_idx, used.cfg_test))
        });
        for (to_idx, cfg_test) in declared.chain(used) {
            if to_idx == from_idx {
                continue;
            }
            referenced.insert(to_idx);
            if !cfg_test {
                runtime_edges.insert((from_idx, to_idx));
            }
        }
    }
    (runtime_edges, referenced)
}

/// Whether `ancestor` encloses `module`, as `crate::mcp` encloses `crate::mcp::surfaces`. A child
/// that uses its ancestor's items (`use super::TTL`) sits inside the module that declares it, so
/// that use is not a dependency cycle.
fn is_ancestor(ancestor: &str, module: &str) -> bool {
    module
        .strip_prefix(ancestor)
        .is_some_and(|rest| rest.starts_with("::"))
}

fn resolve_declared_mod_target(
    owner_file: &Path,
    declared: &DeclaredMod,
    by_module: &HashMap<&str, usize>,
    by_file: &HashMap<PathBuf, usize>,
) -> Option<usize> {
    if let Some(explicit) = &declared.explicit_path {
        let base_dir = owner_file.parent().unwrap_or_else(|| Path::new("."));
        let candidate = base_dir.join(explicit);
        return by_file.get(&normalized_path(&candidate)).copied();
    }
    let target = if declared.scope_path == "crate" {
        format!("crate::{}", declared.name)
    } else {
        format!("{}::{}", declared.scope_path, declared.name)
    };
    by_module.get(target.as_str()).copied()
}

/// Checks immediate parent `mod` files outside the surveyed path (such as `src/untangle.rs` when
/// surveying `src/untangle/`) so submodules declared by their parent are not falsely marked orphan.
fn collect_external_parent_declarations(
    modules: &[RustModule],
    target_modules: &HashMap<&Path, HashMap<&str, usize>>,
    by_file: &HashMap<PathBuf, usize>,
) -> BTreeSet<usize> {
    let mut external_files = BTreeMap::new();
    for module in modules {
        if module.is_root {
            continue;
        }
        let Some((parent_mod, _)) = module.module_path.rsplit_once("::") else {
            continue;
        };
        let by_module = &target_modules[module.target_dir.as_path()];
        if by_module.contains_key(parent_mod) {
            continue;
        }
        for candidate in candidate_parent_files(&module.file) {
            if candidate.starts_with(&module.target_dir) && !by_file.contains_key(&candidate) {
                external_files
                    .entry(candidate)
                    .or_insert((module.target_dir.as_path(), parent_mod));
            }
        }
    }

    let mut declared_indices = BTreeSet::new();
    for (parent_file, (target_dir, parent_mod)) in external_files {
        let Ok(text) = std::fs::read_to_string(&parent_file) else {
            continue;
        };
        let by_module = &target_modules[target_dir];
        let parsed = syntax::parse_as(&text, SupportLang::Rust);
        let mut mods = Vec::new();
        let mut uses = Vec::new();
        collect_items(&parsed.root(), parent_mod, false, &mut mods, &mut uses);
        for declared in &mods {
            if let Some(idx) =
                resolve_declared_mod_target(&parent_file, declared, by_module, by_file)
            {
                declared_indices.insert(idx);
            }
        }
        for used in &uses {
            if let Some(idx) = resolve_use_target(used, by_module) {
                declared_indices.insert(idx);
            }
        }
    }
    declared_indices
}

fn candidate_parent_files(child_file: &Path) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let Some(dir) = child_file.parent() else {
        return candidates;
    };
    candidates.push(dir.join("mod.rs"));
    candidates.push(dir.join("lib.rs"));
    candidates.push(dir.join("main.rs"));
    if let Some(dir_name) = dir.file_name().and_then(|s| s.to_str())
        && let Some(grandparent) = dir.parent()
    {
        candidates.push(grandparent.join(format!("{dir_name}.rs")));
        candidates.push(grandparent.join("lib.rs"));
        candidates.push(grandparent.join("main.rs"));
    }
    candidates
}

fn rust_target_dir(directory: &Path, tree: Tree<'_>, listing: &Listing) -> PathBuf {
    let crate_dir = directory
        .ancestors()
        .take_while(|dir| tree.top.is_none_or(|top| dir.starts_with(top)))
        .find(|dir| listing.exists(&dir.join("Cargo.toml")))
        .or_else(|| {
            directory
                .ancestors()
                .take_while(|dir| {
                    tree.top
                        .is_some_and(|top| *dir != top && dir.starts_with(top))
                })
                .find(|dir| dir.file_name().is_some_and(|name| name == "src"))
                .and_then(Path::parent)
        })
        .or(tree.top)
        .unwrap_or(directory);
    for target_group in ["src/bin", "examples", "tests", "benches"] {
        let group = crate_dir.join(target_group);
        if let Ok(below) = directory.strip_prefix(&group)
            && let Some(target_name) = below.components().next()
        {
            let target = group.join(target_name);
            if listing.exists(&target.join("main.rs")) {
                return target;
            }
        }
    }
    crate_dir.to_path_buf()
}

fn rust_module_path(shown: &str) -> (String, bool) {
    let normalized = shown.replace('\\', "/");
    let stripped = normalized.strip_prefix("src/").unwrap_or(&normalized);
    if matches!(stripped, "lib.rs" | "main.rs" | "build.rs") {
        let name = Path::new(stripped)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("crate");
        let path = if name == "lib" || name == "main" {
            "crate".to_owned()
        } else {
            format!("crate::{name}")
        };
        return (path, true);
    }
    if let Some(bin_rest) = stripped.strip_prefix("bin/") {
        let stem = Path::new(bin_rest)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("bin");
        return (format!("bin::{stem}"), true);
    }
    if let Some((group @ ("examples" | "tests" | "benches"), filename)) = normalized.split_once('/')
        && !filename.contains('/')
    {
        let stem = Path::new(filename)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(filename);
        return (format!("{group}::{stem}"), true);
    }
    let without_ext = stripped
        .strip_suffix("/mod.rs")
        .or_else(|| stripped.strip_suffix(".rs"))
        .unwrap_or(stripped);
    let segments: Vec<&str> = without_ext
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    if segments.is_empty() {
        ("crate".to_owned(), true)
    } else {
        (format!("crate::{}", segments.join("::")), false)
    }
}

/// Collects the `mod` and `use` declarations below `node`, which is in the module `scope_path`.
/// `cfg_test` is whether only a test build compiles `node`.
fn collect_items(
    node: &Node<'_>,
    scope_path: &str,
    cfg_test: bool,
    mods: &mut Vec<DeclaredMod>,
    uses: &mut Vec<UsedPath>,
) {
    let children: Vec<_> = node.children().collect();
    let cfg_test = cfg_test
        || children
            .iter()
            .any(|child| child.kind() == "inner_attribute_item" && is_cfg_test(child));
    let mut pending_path: Option<String> = None;
    let mut pending_cfg_test = false;
    for child in children {
        let kind = child.kind();
        if kind == "attribute_item" {
            if let Some(path) = extract_path_attribute(&child) {
                pending_path = Some(path);
            }
            pending_cfg_test |= is_cfg_test(&child);
            continue;
        }
        if !child.is_named() || matches!(kind.as_ref(), "line_comment" | "block_comment") {
            continue;
        }
        let explicit_path = pending_path.take();
        let cfg_test = std::mem::take(&mut pending_cfg_test) || cfg_test;
        match kind.as_ref() {
            "mod_item" => {
                let Some(name_node) = child.field("name") else {
                    continue;
                };
                let name = name_node.text().into_owned();
                if let Some(body) = child.field("body") {
                    let nested_scope = format!("{scope_path}::{name}");
                    collect_items(&body, &nested_scope, cfg_test, mods, uses);
                } else {
                    mods.push(DeclaredMod {
                        scope_path: scope_path.to_owned(),
                        name,
                        explicit_path,
                        cfg_test,
                    });
                }
            }
            "use_declaration" => {
                if let Some(arg) = child.field("argument") {
                    let mut paths = Vec::new();
                    expand_use_tree(&arg, "", &mut paths);
                    uses.extend(paths.into_iter().map(|path| UsedPath {
                        scope_path: scope_path.to_owned(),
                        path,
                        cfg_test,
                    }));
                }
            }
            _ => collect_items(&child, scope_path, cfg_test, mods, uses),
        }
    }
}

/// Whether `attribute` is a `#[cfg(...)]` that holds only in a test build, such as `cfg(test)` or
/// `cfg(all(test, unix))`.
fn is_cfg_test(attribute: &Node<'_>) -> bool {
    attribute
        .children()
        .find(|child| child.kind() == "attribute")
        .is_some_and(|cfg| {
            cfg.child(0).is_some_and(|name| name.text() == "cfg")
                && cfg
                    .field("arguments")
                    .is_some_and(|predicates| any_needs_test(&predicates))
        })
}

/// Whether one of the `cfg` predicates in the token tree `predicates` is `test`, or an `all` with
/// such a predicate. `not` and `any` can hold without a test build.
fn any_needs_test(predicates: &Node<'_>) -> bool {
    let tokens: Vec<_> = predicates.children().collect();
    tokens.iter().enumerate().any(|(at, token)| {
        let arguments = tokens
            .get(at + 1)
            .filter(|next| next.kind() == "token_tree");
        match token.text().as_ref() {
            "test" => arguments.is_none(),
            "all" => arguments.is_some_and(any_needs_test),
            _ => false,
        }
    })
}

fn extract_path_attribute(attr: &Node<'_>) -> Option<String> {
    let text = attr.text();
    let trimmed = text.trim();
    let inner = trimmed.strip_prefix("#[")?.strip_suffix(']')?.trim();
    let rest = inner.strip_prefix("path")?.trim();
    let value = rest.strip_prefix('=')?.trim();
    let unquoted = value.strip_prefix('"')?.strip_suffix('"')?;
    (!unquoted.is_empty()).then(|| unquoted.to_owned())
}

fn expand_use_tree(node: &Node<'_>, prefix: &str, out: &mut Vec<String>) {
    match node.kind().as_ref() {
        "scoped_identifier" | "identifier" | "crate" | "super" | "self" => {
            let text = node.text().replace(' ', "");
            let joined = join_rust_path(prefix, &text);
            if !joined.is_empty() {
                out.push(joined);
            }
        }
        "use_as_clause" => {
            if let Some(path) = node.field("path") {
                expand_use_tree(&path, prefix, out);
            }
        }
        "use_wildcard" => {
            let text = node.text().replace("::*", "").replace(' ', "");
            let joined = join_rust_path(prefix, &text);
            if !joined.is_empty() {
                out.push(joined);
            }
        }
        "scoped_use_list" => {
            let next_prefix = match node.field("path") {
                Some(path) => join_rust_path(prefix, &path.text().replace(' ', "")),
                None => prefix.to_owned(),
            };
            if let Some(list) = node.field("list") {
                for child in list.children() {
                    if child.is_named() {
                        expand_use_tree(&child, &next_prefix, out);
                    }
                }
            }
        }
        "use_list" => {
            for child in node.children() {
                if child.is_named() {
                    expand_use_tree(&child, prefix, out);
                }
            }
        }
        _ => {}
    }
}

fn join_rust_path(prefix: &str, suffix: &str) -> String {
    let trimmed = suffix.trim_matches(':');
    if trimmed == "self" {
        return prefix.to_owned();
    }
    if prefix.is_empty() {
        trimmed.to_owned()
    } else if trimmed.is_empty() {
        prefix.to_owned()
    } else {
        format!("{prefix}::{trimmed}")
    }
}

fn resolve_use_target(used: &UsedPath, by_module: &HashMap<&str, usize>) -> Option<usize> {
    let current_module = used.scope_path.as_str();
    let raw_use = used.path.as_str();
    let normalized = if raw_use.starts_with("crate::") || raw_use == "crate" {
        raw_use.to_owned()
    } else if let Some(rest) = raw_use.strip_prefix("self::") {
        format!("{current_module}::{rest}")
    } else if raw_use.starts_with("super::") || raw_use == "super" {
        let mut parts: Vec<&str> = current_module.split("::").collect();
        let mut remaining = raw_use;
        while let Some(after) = remaining.strip_prefix("super::") {
            if parts.len() > 1 {
                parts.pop();
            }
            remaining = after;
        }
        if remaining == "super" {
            if parts.len() > 1 {
                parts.pop();
            }
            parts.join("::")
        } else {
            format!("{}::{remaining}", parts.join("::"))
        }
    } else {
        return None;
    };

    let mut candidate = normalized.as_str();
    loop {
        if let Some(&idx) = by_module.get(candidate) {
            return Some(idx);
        }
        let (parent, _) = candidate.rsplit_once("::")?;
        if parent == "crate" {
            return None;
        }
        candidate = parent;
    }
}
