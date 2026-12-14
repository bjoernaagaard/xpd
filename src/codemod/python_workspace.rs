//! Pure Python cross-file AST codemod planner and workspace symbol index.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

use super::files::ByteEdit;
use crate::fix_safety::Applicability;
use crate::imports;
use crate::names::{is_bound, is_parameter_name};
use crate::syntax::{self, Node, Root};

pub(crate) type Sources = BTreeMap<PathBuf, Root>;
pub(crate) type Edits = BTreeMap<PathBuf, Vec<ByteEdit>>;

pub(crate) fn project_root(workspace_root: &Path, paths: &[PathBuf]) -> Result<PathBuf> {
    let mut roots = paths
        .iter()
        .map(|p| fs::canonicalize(workspace_root.join(p)))
        .collect::<std::io::Result<Vec<_>>>()?;
    let first = roots.pop().context("missing workspace path")?;
    let directory = if first.is_file() {
        first.parent().context("missing parent directory")?
    } else {
        &first
    };
    let common = directory
        .ancestors()
        .find(|p| roots.iter().all(|other| other.starts_with(p)))
        .context("paths must share a workspace")?;
    let root = if common.starts_with(workspace_root) {
        workspace_root
    } else {
        common
            .ancestors()
            .find(|p| !p.join("__init__.py").is_file())
            .unwrap_or(common)
    };
    ensure!(
        root.parent().is_some(),
        "workspace paths must share a project directory"
    );
    Ok(root.to_owned())
}

pub(crate) fn edit(node: &Node<'_>, replacement: &str) -> ByteEdit {
    ByteEdit {
        start: node.range().start,
        end: node.range().end,
        replacement: replacement.to_owned(),
    }
}

pub(crate) fn top(node: &Node<'_>) -> bool {
    node.parent().is_some_and(|p| p.kind() == "module")
}

const PYTHON_HARD_KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
    "with", "yield",
];

fn is_valid_python_assign_ident(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    if name.is_ascii() {
        let bytes = name.as_bytes();
        let first_ok = bytes[0].is_ascii_alphabetic() || bytes[0] == b'_';
        let rest_ok = bytes[1..]
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b == b'_');
        return first_ok && rest_ok && !PYTHON_HARD_KEYWORDS.contains(&name);
    }
    libcst_native::parse_module(&format!("{name} = None\n"), None).is_ok()
}

fn has_wildcard_import(tree: &Root) -> bool {
    let src = tree.source();
    src.contains("import")
        && src.contains('*')
        && tree
            .root()
            .dfs()
            .any(|node| node.kind() == "wildcard_import")
}

pub(crate) fn dynamic(tree: &Root) -> bool {
    if tree.root().get_inner_node().has_error() {
        return true;
    }
    let src = tree.source();
    if !(src.contains("eval")
        || src.contains("exec")
        || src.contains("locals")
        || src.contains("globals")
        || src.contains("vars"))
    {
        return false;
    }
    tree.root().dfs().any(|n| {
        n.kind() == "identifier"
            && matches!(
                n.text().as_ref(),
                "eval" | "exec" | "locals" | "globals" | "vars"
            )
    })
}

/// Whether `tree` resolves names in ways a static rewrite cannot follow: [`dynamic`] code, a
/// wildcard import, or attribute reflection through `getattr`, `setattr`, `delattr` or `hasattr`.
pub(crate) fn reflective(tree: &Root) -> bool {
    if dynamic(tree) {
        return true;
    }
    let src = tree.source();
    if !(src.contains('*')
        || src.contains("getattr")
        || src.contains("setattr")
        || src.contains("delattr")
        || src.contains("hasattr"))
    {
        return false;
    }
    tree.root().dfs().any(|n| {
        n.kind() == "wildcard_import"
            || n.kind() == "identifier"
                && matches!(
                    n.text().as_ref(),
                    "getattr" | "setattr" | "delattr" | "hasattr"
                )
    })
}

pub(crate) fn binds(n: &Node<'_>) -> bool {
    is_bound(n) || is_parameter_name(n)
}

pub(crate) fn identifiers<'a>(tree: &'a Root, name: &str) -> std::vec::IntoIter<Node<'a>> {
    if !tree.source().contains(name) {
        return Vec::new().into_iter();
    }
    tree.root()
        .dfs()
        .filter(|n| n.kind() == "identifier" && n.text() == name)
        .collect::<Vec<_>>()
        .into_iter()
}

pub(crate) fn label(n: &Node<'_>) -> bool {
    n.parent().is_some_and(|p| match p.kind().as_ref() {
        "attribute" => p.field("attribute").is_some_and(|a| a.range() == n.range()),
        "keyword_argument" => p.field("name").is_some_and(|a| a.range() == n.range()),
        _ => false,
    })
}

pub(crate) fn imported_name(n: &Node<'_>) -> bool {
    n.ancestors().take_while(|p| p.kind() != "block").any(|p| {
        matches!(
            p.kind().as_ref(),
            "import_statement" | "import_from_statement"
        )
    })
}

fn references(tree: &Root, old: &str, new: &str, except: &Range<usize>) -> Option<Vec<ByteEdit>> {
    let mut edits = Vec::new();
    for n in identifiers(tree, old).filter(|n| !except.contains(&n.range().start) && !label(n)) {
        if binds(&n) {
            return None;
        }
        if !imported_name(&n) {
            edits.push(edit(&n, new));
        }
    }
    Some(edits)
}

pub(crate) fn collides(tree: &Root, new: &str, except: &Range<usize>) -> bool {
    identifiers(tree, new).any(|n| {
        !except.contains(&n.range().start) && !label(&n) && (!imported_name(&n) || binds(&n))
    })
}

/// Cached single-file feasibility check for a workspace codemod rule, reusing `FilePlanCache`.
pub(crate) fn can_plan_locally_cached<'a>(
    tree: &'a Root,
    rule: &str,
    n: &Node<'_>,
    cache: &FilePlanCache<'a>,
) -> bool {
    if cache.is_dynamic {
        return false;
    }
    match (rule, n.kind().as_ref()) {
        ("wildcard-import", "import_from_statement") => {
            top(n) && cache.wildcard_count == 1 && !cache.has_all()
        }
        ("import-alias", "aliased_import") => {
            let Some(parent) = n.parent() else {
                return false;
            };
            if !top(&parent) {
                return false;
            }
            let (Some(old_node), Some(new_node)) = (n.field("alias"), n.field("name")) else {
                return false;
            };
            let old = old_node.text().into_owned();
            let new = new_node.text().into_owned();
            if new.contains('.')
                || new == old
                || cache.wildcard_count > 0
                || cache.collides(&new, &n.range())
            {
                return false;
            }
            let Some(mut edits) = cache.references(&old, &new, &n.range()) else {
                return false;
            };
            cache.export_strings(tree, &old, &new, &mut edits).is_some()
        }
        ("symbol-alias", "assignment" | "type_alias_statement" | "class_definition")
        | ("module-private-name", "assignment" | "function_definition" | "class_definition")
        | ("pass-through-function", "function_definition") => {
            rename_definition_local_cached(tree, cache, rule, n).is_some()
        }
        _ => false,
    }
}

struct FileIndexEntry {
    targets: Vec<PathBuf>,
    attrs: Vec<String>,
    str_refs: Vec<String>,
    is_dynamic: bool,
    has_wildcard: bool,
    has_all: bool,
}

fn extract_file_index_entries(file: &Path, tree: &Root, sources: &Sources) -> FileIndexEntry {
    let mut targets = BTreeSet::new();
    let mut attrs = BTreeSet::new();
    let mut str_refs = BTreeSet::new();
    let mut is_dynamic = tree.root().get_inner_node().has_error();
    let mut has_wildcard = false;
    let mut has_all = false;
    let src = tree.source();
    if src.contains("import") {
        for imported in imports::imported_with(file, tree, |p| sources.contains_key(p)) {
            targets.insert(imported.module);
        }
    }
    let has_from = src.contains("from");
    for node in tree.root().dfs() {
        match node.kind().as_ref() {
            "import_from_statement" if has_from => {
                if let Some(target) =
                    imports::resolve_from_module(file, &node, &|p| sources.contains_key(p))
                {
                    targets.insert(target);
                }
            }
            "wildcard_import" => {
                has_wildcard = true;
            }
            "identifier" => {
                let text = &src[node.range()];
                if text == "__all__" {
                    has_all = true;
                } else if !is_dynamic
                    && matches!(text, "eval" | "exec" | "locals" | "globals" | "vars")
                {
                    is_dynamic = true;
                }
            }
            "attribute" => {
                if let Some(attr) = node.field("attribute")
                    && attr.kind() == "identifier"
                {
                    attrs.insert(attr.text().into_owned());
                }
            }
            "string" => {
                if let Some(val) = syntax::python_string_literal(&node) {
                    let leaf = val.rsplit(['.', ':']).next().unwrap_or(val.as_str());
                    if !leaf.is_empty()
                        && leaf.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    {
                        str_refs.insert(leaf.to_owned());
                    }
                }
            }
            _ => {}
        }
    }
    FileIndexEntry {
        targets: targets.into_iter().collect(),
        attrs: attrs.into_iter().collect(),
        str_refs: str_refs.into_iter().collect(),
        is_dynamic,
        has_wildcard,
        has_all,
    }
}

pub(crate) struct WorkspaceIndex {
    importers_of: BTreeMap<PathBuf, BTreeSet<PathBuf>>,
    attr_files: BTreeMap<String, BTreeSet<PathBuf>>,
    string_refs: BTreeMap<String, BTreeSet<PathBuf>>,
    file_imports: BTreeMap<PathBuf, Vec<PathBuf>>,
    file_attrs: BTreeMap<PathBuf, Vec<String>>,
    file_string_refs: BTreeMap<PathBuf, Vec<String>>,
    dynamic_files: HashSet<PathBuf>,
    wildcard_files: HashSet<PathBuf>,
    has_all_files: HashSet<PathBuf>,
}

impl WorkspaceIndex {
    pub(crate) fn build(sources: &Sources) -> Self {
        let items: Vec<(&PathBuf, &Root)> = sources.iter().collect();
        let entries: Vec<(&PathBuf, FileIndexEntry)> = crate::scan::par_map_lpt(
            &items,
            |(_, tree)| tree.source().len(),
            |(file, tree)| (*file, extract_file_index_entries(file, tree, sources)),
        );
        let mut idx = Self {
            importers_of: BTreeMap::new(),
            attr_files: BTreeMap::new(),
            string_refs: BTreeMap::new(),
            file_imports: BTreeMap::new(),
            file_attrs: BTreeMap::new(),
            file_string_refs: BTreeMap::new(),
            dynamic_files: HashSet::new(),
            wildcard_files: HashSet::new(),
            has_all_files: HashSet::new(),
        };
        for (file, entry) in entries {
            for target in &entry.targets {
                idx.importers_of
                    .entry(target.clone())
                    .or_default()
                    .insert(file.clone());
            }
            for attr in &entry.attrs {
                idx.attr_files
                    .entry(attr.clone())
                    .or_default()
                    .insert(file.clone());
            }
            for s in &entry.str_refs {
                idx.string_refs
                    .entry(s.clone())
                    .or_default()
                    .insert(file.clone());
            }
            if entry.is_dynamic {
                idx.dynamic_files.insert(file.clone());
            }
            if entry.has_wildcard {
                idx.wildcard_files.insert(file.clone());
            }
            if entry.has_all {
                idx.has_all_files.insert(file.clone());
            }
            idx.file_imports.insert(file.clone(), entry.targets);
            idx.file_attrs.insert(file.clone(), entry.attrs);
            idx.file_string_refs.insert(file.clone(), entry.str_refs);
        }
        idx
    }

    pub(crate) fn reindex_file(&mut self, file: &Path, sources: &Sources) {
        if let Some(prev_targets) = self.file_imports.remove(file) {
            for target in prev_targets {
                if let Some(set) = self.importers_of.get_mut(&target) {
                    set.remove(file);
                }
            }
        }
        if let Some(prev_attrs) = self.file_attrs.remove(file) {
            for attr in prev_attrs {
                if let Some(set) = self.attr_files.get_mut(&attr) {
                    set.remove(file);
                }
            }
        }
        if let Some(prev_strs) = self.file_string_refs.remove(file) {
            for s in prev_strs {
                if let Some(set) = self.string_refs.get_mut(&s) {
                    set.remove(file);
                }
            }
        }
        self.dynamic_files.remove(file);
        self.wildcard_files.remove(file);
        self.has_all_files.remove(file);
        let Some(tree) = sources.get(file) else {
            return;
        };
        let entry = extract_file_index_entries(file, tree, sources);
        for target in &entry.targets {
            self.importers_of
                .entry(target.clone())
                .or_default()
                .insert(file.to_path_buf());
        }
        for attr in &entry.attrs {
            self.attr_files
                .entry(attr.clone())
                .or_default()
                .insert(file.to_path_buf());
        }
        for s in &entry.str_refs {
            self.string_refs
                .entry(s.clone())
                .or_default()
                .insert(file.to_path_buf());
        }
        if entry.is_dynamic {
            self.dynamic_files.insert(file.to_path_buf());
        }
        if entry.has_wildcard {
            self.wildcard_files.insert(file.to_path_buf());
        }
        if entry.has_all {
            self.has_all_files.insert(file.to_path_buf());
        }
        self.file_imports.insert(file.to_path_buf(), entry.targets);
        self.file_attrs.insert(file.to_path_buf(), entry.attrs);
        self.file_string_refs
            .insert(file.to_path_buf(), entry.str_refs);
    }

    fn is_dynamic(&self, file: &Path) -> bool {
        self.dynamic_files.contains(file)
    }

    fn is_wildcard(&self, file: &Path) -> bool {
        self.wildcard_files.contains(file)
    }

    fn has_all(&self, file: &Path) -> bool {
        self.has_all_files.contains(file)
    }

    /// Workspace files whose imports resolve to `module`.
    pub(crate) fn importers(&self, module: &Path) -> impl Iterator<Item = &PathBuf> {
        self.importers_of.get(module).into_iter().flatten()
    }

    fn candidate_callers(&self, module: &Path, old: &str) -> BTreeSet<PathBuf> {
        let mut out = self.importers_of.get(module).cloned().unwrap_or_default();
        if let Some(files) = self.attr_files.get(old) {
            out.extend(files.iter().cloned());
        }
        out
    }

    fn has_external_string_ref(&self, module: &Path, old: &str) -> bool {
        self.string_refs
            .get(old)
            .is_some_and(|files| files.iter().any(|f| f != module))
    }
}

fn find_node_at(node: Node<'_>, line: usize, col: usize) -> Option<Node<'_>> {
    let start = node.start_pos();
    let end = node.end_pos();
    if line < start.line() + 1 || line > end.line() + 1 {
        return None;
    }
    if start.line() + 1 == line
        && start.column(&node) + 1 == col
        && matches!(
            node.kind().as_ref(),
            "aliased_import"
                | "assignment"
                | "type_alias_statement"
                | "function_definition"
                | "class_definition"
                | "import_from_statement"
        )
    {
        return Some(node);
    }
    for child in node.children() {
        if let Some(found) = find_node_at(child, line, col) {
            return Some(found);
        }
    }
    None
}

/// Shared parallel parse of all Python files in a workspace for Stage B reconciliation and enrichment.
pub(crate) struct ParsedPythonWorkspace {
    pub(crate) canon_root: PathBuf,
    pub(crate) sources: Sources,
    pub(crate) shown_by_abs: HashMap<PathBuf, PathBuf>,
    pub(crate) abs_by_shown: HashMap<PathBuf, PathBuf>,
}

/// Per-file AST summary built in one DFS pass and reused across all workspace-fix checks in the file.
pub(crate) struct FilePlanCache<'a> {
    is_dynamic: bool,
    wildcard_count: usize,
    ident_nodes: HashMap<&'a str, Vec<Node<'a>>>,
    strings: Vec<Node<'a>>,
    implicit_exports_line: OnceCell<Option<String>>,
    literal_exports: OnceCell<Option<Vec<Node<'a>>>>,
}

impl<'a> FilePlanCache<'a> {
    pub(crate) fn new(tree: &'a Root) -> Self {
        let src = tree.source();
        let mut is_dynamic = tree.root().get_inner_node().has_error();
        let mut wildcard_count = 0usize;
        let mut ident_nodes: HashMap<&'a str, Vec<Node<'a>>> = HashMap::new();
        let mut strings = Vec::new();
        for node in tree.root().dfs() {
            match node.kind().as_ref() {
                "identifier" => {
                    let text = &src[node.range()];
                    if !is_dynamic
                        && matches!(text, "eval" | "exec" | "locals" | "globals" | "vars")
                    {
                        is_dynamic = true;
                    }
                    ident_nodes.entry(text).or_default().push(node);
                }
                "wildcard_import" => {
                    wildcard_count += 1;
                }
                "string" => {
                    strings.push(node);
                }
                _ => {}
            }
        }
        Self {
            is_dynamic,
            wildcard_count,
            ident_nodes,
            strings,
            implicit_exports_line: OnceCell::new(),
            literal_exports: OnceCell::new(),
        }
    }

    fn has_all(&self) -> bool {
        self.ident_nodes.contains_key("__all__")
    }

    fn collides(&self, new: &str, except: &Range<usize>) -> bool {
        let Some(nodes) = self.ident_nodes.get(new) else {
            return false;
        };
        nodes.iter().any(|n| {
            !except.contains(&n.range().start) && !label(n) && (!imported_name(n) || binds(n))
        })
    }

    fn references(&self, old: &str, new: &str, except: &Range<usize>) -> Option<Vec<ByteEdit>> {
        let Some(nodes) = self.ident_nodes.get(old) else {
            return Some(Vec::new());
        };
        let mut edits = Vec::new();
        for n in nodes
            .iter()
            .filter(|n| !except.contains(&n.range().start) && !label(n))
        {
            if binds(n) {
                return None;
            }
            if !imported_name(n) {
                edits.push(edit(n, new));
            }
        }
        Some(edits)
    }

    fn export_strings(
        &self,
        tree: &'a Root,
        old: &str,
        new: &str,
        edits: &mut Vec<ByteEdit>,
    ) -> Option<()> {
        let exports: &[Node<'a>] = if self.has_all() {
            self.literal_exports
                .get_or_init(|| literal_exports(tree))
                .as_deref()?
        } else {
            &[]
        };
        let src = tree.source();
        for n in &self.strings {
            let text = &src[n.range()];
            if !text.contains(old) {
                continue;
            }
            if !text
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .any(|word| word == old)
            {
                continue;
            }
            if !exports.iter().any(|e| e.range() == n.range())
                || syntax::python_string_literal(n)?.as_str() != old
            {
                return None;
            }
            edits.push(edit(n, &text.replace(old, new)));
        }
        Some(())
    }

    fn implicit_exports_line(&self, tree: &Root) -> Option<&str> {
        self.implicit_exports_line
            .get_or_init(|| {
                let exports = implicit_exports(tree)?;
                let names = exports
                    .iter()
                    .map(|s| format!("\"{s}\""))
                    .collect::<Vec<_>>()
                    .join(", ");
                Some(format!("\n__all__ = [{names}]\n"))
            })
            .as_deref()
    }
}

/// Parses all Python files in `files`/`sources` once in parallel for shared Stage B passes.
pub(crate) fn parse_python_workspace(
    root: &Path,
    files: &[PathBuf],
    sources: &[Option<String>],
) -> ParsedPythonWorkspace {
    let canon_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let py_indices: Vec<usize> = files
        .iter()
        .enumerate()
        .filter_map(|(idx, path)| {
            sources[idx].as_deref()?;
            (path.extension().and_then(|e| e.to_str()) == Some("py")).then_some(idx)
        })
        .collect();
    let parsed: Vec<(PathBuf, PathBuf, Root)> = crate::scan::par_map_lpt(
        &py_indices,
        |&idx| sources[idx].as_deref().map_or(0, str::len),
        |&idx| {
            let path = &files[idx];
            let text = sources[idx].as_deref().expect("filtered py source");
            let abs = fs::canonicalize(root.join(path)).unwrap_or_else(|_| canon_root.join(path));
            (abs, path.clone(), syntax::parse(text))
        },
    );
    let mut parsed_sources = Sources::new();
    let mut shown_by_abs = HashMap::with_capacity(parsed.len());
    let mut abs_by_shown = HashMap::with_capacity(parsed.len());
    for (abs, shown, tree) in parsed {
        shown_by_abs.insert(abs.clone(), shown.clone());
        abs_by_shown.insert(shown, abs.clone());
        parsed_sources.insert(abs, tree);
    }
    ParsedPythonWorkspace {
        canon_root,
        sources: parsed_sources,
        shown_by_abs,
        abs_by_shown,
    }
}

type FileReconcileGroup = (
    PathBuf,
    Vec<(usize, String, Option<crate::report::Position>)>,
);

/// Demotes workspace Python issues whose cross-file planner declines to `fix: None` + `RefactorBrief`.
pub(crate) fn reconcile_workspace_fixes_parsed(
    root: &Path,
    workspace: &ParsedPythonWorkspace,
    issues: &mut [crate::report::Issue],
) {
    let mut by_file: HashMap<PathBuf, Vec<(usize, String, Option<crate::report::Position>)>> =
        HashMap::new();
    for (idx, issue) in issues.iter().enumerate() {
        if issue.fix != Some(Applicability::Unsafe)
            || !crate::fix_spec::is_python_workspace_fix_rule(issue.id.package(), issue.id.name())
        {
            continue;
        }
        let abs = if let Some(cached) = workspace.abs_by_shown.get(&issue.file) {
            cached.clone()
        } else {
            fs::canonicalize(root.join(&issue.file))
                .unwrap_or_else(|_| workspace.canon_root.join(&issue.file))
        };
        by_file
            .entry(abs)
            .or_default()
            .push((idx, issue.id.name().to_owned(), issue.position));
    }
    if by_file.is_empty() {
        return;
    }
    let index = WorkspaceIndex::build(&workspace.sources);
    let groups: Vec<FileReconcileGroup> = by_file.into_iter().collect();
    let outcomes: Vec<Vec<(usize, bool)>> = crate::scan::par_map_lpt(
        &groups,
        |(abs, _)| workspace.sources.get(abs).map_or(0, |t| t.source().len()),
        |(abs, group)| {
            let Some(tree) = workspace.sources.get(abs) else {
                return group.iter().map(|(idx, _, _)| (*idx, false)).collect();
            };
            if index.is_dynamic(abs) {
                return group.iter().map(|(idx, _, _)| (*idx, false)).collect();
            }
            let file_cache = FilePlanCache::new(tree);
            let ctx = PlanCtx {
                sources: &workspace.sources,
                index: Some(&index),
                path: abs,
                tree,
                file_cache: Some(&file_cache),
            };
            group
                .iter()
                .map(|(idx, rule_name, pos)| {
                    let feasible = pos
                        .and_then(|p| {
                            let matched = find_node_at(tree.root(), p.line, p.column)?;
                            plan_with_ctx(&ctx, rule_name, &matched)
                        })
                        .is_some();
                    (*idx, feasible)
                })
                .collect()
        },
    );
    for group_out in outcomes {
        for (idx, feasible) in group_out {
            if !feasible {
                issues[idx].fix = None;
                if issues[idx].fix_plan.is_none() {
                    issues[idx].fix_plan = Some(crate::fix_spec::FixPlanKind::RefactorBrief);
                }
            }
        }
    }
}

struct PlanCtx<'a> {
    sources: &'a Sources,
    index: Option<&'a WorkspaceIndex>,
    path: &'a Path,
    tree: &'a Root,
    file_cache: Option<&'a FilePlanCache<'a>>,
}

impl PlanCtx<'_> {
    fn is_dynamic(&self) -> bool {
        self.index
            .map_or_else(|| dynamic(self.tree), |idx| idx.is_dynamic(self.path))
    }

    fn is_wildcard(&self) -> bool {
        if let Some(cache) = self.file_cache {
            cache.wildcard_count > 0
        } else {
            self.index.map_or_else(
                || has_wildcard_import(self.tree),
                |idx| idx.is_wildcard(self.path),
            )
        }
    }

    fn collides(&self, new: &str, except: &Range<usize>) -> bool {
        self.file_cache.map_or_else(
            || collides(self.tree, new, except),
            |cache| cache.collides(new, except),
        )
    }

    fn references(&self, old: &str, new: &str, except: &Range<usize>) -> Option<Vec<ByteEdit>> {
        self.file_cache.map_or_else(
            || references(self.tree, old, new, except),
            |cache| cache.references(old, new, except),
        )
    }

    fn export_strings(&self, old: &str, new: &str, edits: &mut Vec<ByteEdit>) -> Option<()> {
        if let Some(cache) = self.file_cache {
            cache.export_strings(self.tree, old, new, edits)
        } else {
            export_strings(self.tree, old, new, edits)
        }
    }
}

pub(crate) fn plan_with_index(
    sources: &Sources,
    index: Option<&WorkspaceIndex>,
    path: &Path,
    tree: &Root,
    rule: &str,
    n: &Node<'_>,
) -> Option<Edits> {
    let ctx = PlanCtx {
        sources,
        index,
        path,
        tree,
        file_cache: None,
    };
    plan_with_ctx(&ctx, rule, n)
}

fn plan_with_ctx(ctx: &PlanCtx<'_>, rule: &str, n: &Node<'_>) -> Option<Edits> {
    if ctx.is_dynamic() {
        return None;
    }
    match (rule, n.kind().as_ref()) {
        ("wildcard-import", "import_from_statement") => {
            let edits = wildcard(ctx.sources, ctx.index, ctx.path, ctx.tree, n)?;
            Some(BTreeMap::from([(ctx.path.to_owned(), edits)]))
        }
        ("import-alias", "aliased_import") => {
            if !top(&n.parent()?) {
                return None;
            }
            let old = n.field("alias")?.text().into_owned();
            let new = n.field("name")?.text().into_owned();
            if new.contains('.')
                || new == old
                || ctx.collides(&new, &n.range())
                || ctx.is_wildcard()
            {
                return None;
            }
            let mut edits = ctx.references(&old, &new, &n.range())?;
            edits.push(edit(n, &new));
            ctx.export_strings(&old, &new, &mut edits)?;
            if imported_elsewhere(ctx.sources, ctx.index, ctx.path, &old)
                || string_referenced_elsewhere(ctx.sources, ctx.index, ctx.path, &old)
            {
                return None;
            }
            Some(BTreeMap::from([(ctx.path.to_owned(), edits)]))
        }
        ("symbol-alias", "assignment" | "type_alias_statement" | "class_definition")
        | ("module-private-name", "assignment" | "function_definition" | "class_definition")
        | ("pass-through-function", "function_definition") => rename_definition(ctx, rule, n),
        _ => None,
    }
}

fn rename_definition_local_cached<'a>(
    tree: &'a Root,
    cache: &FilePlanCache<'a>,
    rule: &str,
    n: &Node<'_>,
) -> Option<(String, String, Vec<ByteEdit>)> {
    rename_definition_local_with_cache(tree, Some(cache), None, rule, n)
}

fn rename_definition_local_with_cache<'a>(
    tree: &'a Root,
    cache: Option<&FilePlanCache<'a>>,
    indexed: Option<(&WorkspaceIndex, &Path)>,
    rule: &str,
    n: &Node<'_>,
) -> Option<(String, String, Vec<ByteEdit>)> {
    if rule == "module-private-name"
        && n.parent()
            .is_some_and(|p| p.kind() == "decorated_definition")
    {
        return None;
    }
    let owner = statement(n)?;
    let name = n.field("left").or_else(|| n.field("name"))?;
    let old = name.text().into_owned();
    let new = match rule {
        "symbol-alias" => symbol_alias_target(n)?,
        "pass-through-function" => forwarding(n)?,
        _ => old.strip_prefix('_')?.to_owned(),
    };
    let private = rule == "module-private-name";
    if new == old
        || new.is_empty()
        || private && (new.starts_with('_') || !is_valid_python_assign_ident(&new))
    {
        return None;
    }
    let is_wildcard = if let Some(c) = cache {
        c.wildcard_count > 0
    } else if let Some((idx, path)) = indexed {
        idx.is_wildcard(path)
    } else {
        has_wildcard_import(tree)
    };
    if is_wildcard {
        return None;
    }
    if private {
        let has_collision = cache.map_or_else(
            || collides(tree, &new, &name.range()),
            |c| c.collides(&new, &name.range()),
        );
        if has_collision {
            return None;
        }
    } else if !stable_target(
        tree,
        &new,
        (rule == "symbol-alias").then(|| owner.range().start),
    ) {
        return None;
    }
    let except = if private { name.range() } else { owner.range() };
    let mut edits = cache.map_or_else(
        || references(tree, &old, &new, &except),
        |c| c.references(&old, &new, &except),
    )?;
    if private {
        edits.push(edit(&name, &new));
        let has_all = if let Some(c) = cache {
            c.has_all()
        } else if let Some((idx, path)) = indexed {
            idx.has_all(path)
        } else {
            identifiers(tree, "__all__").next().is_some()
        };
        if !has_all {
            let line = if let Some(c) = cache {
                c.implicit_exports_line(tree)?.to_owned()
            } else {
                let exports = implicit_exports(tree)?;
                let names = exports
                    .iter()
                    .map(|s| format!("\"{s}\""))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("\n__all__ = [{names}]\n")
            };
            let end = tree.source().len();
            edits.push(ByteEdit {
                start: end,
                end,
                replacement: line,
            });
        }
    } else {
        edits.push(delete_owner_edit(tree, &owner)?);
    }
    if let Some(c) = cache {
        c.export_strings(tree, &old, &new, &mut edits)?;
    } else {
        export_strings(tree, &old, &new, &mut edits)?;
    }
    Some((old, new, edits))
}

fn delete_owner_edit(tree: &Root, owner: &Node<'_>) -> Option<ByteEdit> {
    let rest = &tree.source()[owner.range().end..];
    let trailing = rest.split('\n').next().unwrap_or("");
    let trimmed = trailing.trim();
    if !trimmed.is_empty() && !trimmed.starts_with('#') {
        return None;
    }
    let mut end = owner.range().end + trailing.len();
    if tree.source().as_bytes().get(end) == Some(&b'\n') {
        end += 1;
    }
    Some(ByteEdit {
        start: owner.range().start,
        end,
        replacement: String::new(),
    })
}

fn rename_definition(ctx: &PlanCtx<'_>, rule: &str, n: &Node<'_>) -> Option<Edits> {
    let (old, new, edits) = rename_definition_local_with_cache(
        ctx.tree,
        ctx.file_cache,
        ctx.index.map(|idx| (idx, ctx.path)),
        rule,
        n,
    )?;
    if string_referenced_elsewhere(ctx.sources, ctx.index, ctx.path, &old) {
        return None;
    }
    let mut changes = BTreeMap::from([(ctx.path.to_owned(), edits)]);
    if let Some(idx) = ctx.index {
        for file in idx.candidate_callers(ctx.path, &old) {
            let Some(caller) = ctx.sources.get(&file) else {
                continue;
            };
            let edits = caller_edits(ctx.sources, Some(idx), &file, caller, ctx.path, &old, &new)?;
            if !edits.is_empty() {
                changes.entry(file).or_default().extend(edits);
            }
        }
    } else {
        for (file, caller) in ctx.sources {
            let edits = caller_edits(ctx.sources, None, file, caller, ctx.path, &old, &new)?;
            if !edits.is_empty() {
                changes.entry(file.clone()).or_default().extend(edits);
            }
        }
    }
    Some(changes)
}

fn symbol_alias_target(n: &Node<'_>) -> Option<String> {
    match n.kind().as_ref() {
        "assignment" => n
            .field("right")
            .filter(|r| r.kind() == "identifier")
            .map(|r| r.text().into_owned()),
        "type_alias_statement" => n
            .named_children()
            .nth(1)
            .filter(|r| r.kind() == "identifier")
            .map(|r| r.text().into_owned()),
        "class_definition" => {
            let bases: Vec<Node<'_>> = n
                .field("superclasses")?
                .named_children()
                .filter(|c| c.kind() != "comment")
                .collect();
            if bases.len() != 1 || bases[0].kind() != "identifier" {
                return None;
            }
            let body = n.field("body")?;
            let stmts: Vec<Node<'_>> = body
                .named_children()
                .filter(|c| c.kind() != "comment")
                .collect();
            let empty_body = stmts.len() == 1
                && (stmts[0].kind() == "pass_statement"
                    || stmts[0].kind() == "expression_statement" && stmts[0].text() == "...");
            empty_body.then(|| bases[0].text().into_owned())
        }
        _ => None,
    }
}

fn statement<'a>(n: &Node<'a>) -> Option<Node<'a>> {
    let p = n.parent()?;
    let stmt = if matches!(
        p.kind().as_ref(),
        "expression_statement" | "decorated_definition"
    ) {
        p
    } else {
        n.clone()
    };
    top(&stmt).then_some(stmt)
}

fn forwarding(n: &Node<'_>) -> Option<String> {
    if n.children().any(|c| c.kind() == "async") {
        return None;
    }
    let body = n.field("body")?;
    let mut executable = Vec::new();
    let mut seen_code = false;
    for child in body.named_children() {
        if child.kind().contains("comment") {
            continue;
        }
        if !seen_code && crate::python_ast::is_docstring(&child) {
            seen_code = true;
            continue;
        }
        seen_code = true;
        executable.push(child);
    }
    let ret = match executable.as_slice() {
        [only] if only.kind() == "return_statement" => only,
        [first, second]
            if is_deprecation_warn_stmt(first) && second.kind() == "return_statement" =>
        {
            second
        }
        _ => return None,
    };
    let call = ret.named_children().next()?;
    let target = call
        .field("function")
        .filter(|f| f.kind() == "identifier")?;
    let params = forwarded_parameters(n)?;
    let args = call.field("arguments")?;
    if !params.iter().map(String::as_str).eq(args
        .named_children()
        .map(|arg| &n.root().source()[arg.range()]))
        || params
            .iter()
            .any(|p| p.trim_start_matches('*') == target.text())
    {
        return None;
    }
    let target_name = target.text();
    let target_def = n.root().root().named_children().find(|stmt| {
        stmt.kind() == "function_definition"
            && stmt
                .field("name")
                .is_some_and(|id| id.text() == target_name)
    });
    if let Some(def) = target_def
        && forwarded_parameters(&def)? != params
    {
        return None;
    }
    Some(target_name.into_owned())
}

fn is_deprecation_warn_stmt(stmt: &Node<'_>) -> bool {
    if stmt.kind() != "expression_statement" {
        return false;
    }
    let Some(call) = stmt.named_children().next().filter(|n| n.kind() == "call") else {
        return false;
    };
    let is_warn = call.field("function").is_some_and(|func_node| {
        (func_node.kind() == "identifier" && func_node.text() == "warn")
            || (func_node.kind() == "attribute"
                && func_node
                    .field("attribute")
                    .is_some_and(|attr| attr.text() == "warn"))
    });
    is_warn
        && call.field("arguments").is_some_and(|args| {
            args.dfs().any(|item| {
                item.kind() == "identifier"
                    && matches!(
                        item.text().as_ref(),
                        "DeprecationWarning" | "PendingDeprecationWarning"
                    )
            })
        })
}

fn forwarded_parameters(function: &Node<'_>) -> Option<Vec<String>> {
    function
        .field("parameters")?
        .named_children()
        .map(|p| {
            let parameter = if p.kind() == "typed_parameter" {
                p.named_children().next()?
            } else {
                p
            };
            matches!(
                parameter.kind().as_ref(),
                "identifier" | "list_splat_pattern" | "dictionary_splat_pattern"
            )
            .then(|| parameter.text().into_owned())
        })
        .collect()
}

pub(crate) fn stable_target(tree: &Root, new: &str, before: Option<usize>) -> bool {
    let mut bindings = identifiers(tree, new).filter(binds);
    let Some(binding) = bindings.next() else {
        return false;
    };
    if bindings.next().is_some() || before.is_some_and(|end| binding.range().start >= end) {
        return false;
    }
    if is_parameter_name(&binding) {
        return false;
    }
    binding
        .ancestors()
        .take_while(|p| p.kind() != "block")
        .any(|p| {
            top(&p)
                && matches!(
                    p.kind().as_ref(),
                    "expression_statement"
                        | "function_definition"
                        | "class_definition"
                        | "decorated_definition"
                        | "import_statement"
                        | "import_from_statement"
                )
        })
}

pub(crate) fn literal_exports(tree: &Root) -> Option<Vec<Node<'_>>> {
    let mut uses = identifiers(tree, "__all__");
    let left = uses.next()?;
    let assignment = left.parent()?;
    if uses.next().is_some()
        || assignment.kind() != "assignment"
        || statement(&assignment).is_none()
        || assignment.field("left")?.range() != left.range()
    {
        return None;
    }
    let value = assignment.field("right")?;
    if !matches!(value.kind().as_ref(), "list" | "tuple") {
        return None;
    }
    let items = value.named_children().collect::<Vec<_>>();
    items
        .iter()
        .all(|n| syntax::python_string_literal(n).is_some())
        .then_some(items)
}

fn export_strings(tree: &Root, old: &str, new: &str, edits: &mut Vec<ByteEdit>) -> Option<()> {
    let exports = if identifiers(tree, "__all__").next().is_some() {
        literal_exports(tree)?
    } else {
        Vec::new()
    };
    if !tree.source().contains(old) {
        return Some(());
    }
    for n in tree.root().dfs().filter(|n| {
        n.kind() == "string"
            && n.text()
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .any(|word| word == old)
    }) {
        if !exports.iter().any(|e| e.range() == n.range())
            || syntax::python_string_literal(&n)?.as_str() != old
        {
            return None;
        }
        edits.push(edit(&n, &n.text().replace(old, new)));
    }
    Some(())
}

fn implicit_exports(tree: &Root) -> Option<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for stmt in tree.root().named_children() {
        let n = if stmt.kind() == "decorated_definition" {
            stmt.field("definition")?
        } else {
            stmt
        };
        let name = match n.kind().as_ref() {
            "function_definition" | "class_definition" => n.field("name")?,
            "comment" | "pass_statement" => continue,
            "expression_statement" => {
                let value = n.named_children().next()?;
                if value.kind() == "string" {
                    continue;
                }
                let left = value.field("left")?;
                if value.kind() != "assignment"
                    || left.kind() != "identifier"
                    || value.field("right")?.kind() == "assignment"
                {
                    return None;
                }
                left
            }
            "import_statement" | "import_from_statement" => {
                if n.children().any(|c| c.kind() == "wildcard_import") {
                    return None;
                }
                if n.field("module_name")
                    .is_some_and(|m| m.text() == "__future__")
                {
                    continue;
                }
                for item in n.field_children("name") {
                    let bound = item.field("alias").unwrap_or(item);
                    let text = bound.text();
                    let first = text.split('.').next()?;
                    if !first.starts_with('_') {
                        names.insert(first.to_owned());
                    }
                }
                continue;
            }
            _ => return None,
        };
        if !name.text().starts_with('_') {
            names.insert(name.text().into_owned());
        }
    }
    Some(names)
}

fn wildcard(
    sources: &Sources,
    index: Option<&WorkspaceIndex>,
    path: &Path,
    tree: &Root,
    n: &Node<'_>,
) -> Option<Vec<ByteEdit>> {
    if !top(n)
        || tree
            .root()
            .dfs()
            .filter(|child| child.kind() == "wildcard_import")
            .count()
            != 1
        || identifiers(tree, "__all__").next().is_some()
    {
        return None;
    }
    let star = n.children().find(|c| c.kind() == "wildcard_import")?;
    let module = imports::resolve_from_module(path, n, &|p| sources.contains_key(p))?;
    let defs = sources.get(&module)?;
    if dynamic(defs) {
        return None;
    }
    let exports = if identifiers(defs, "__all__").next().is_some() {
        literal_exports(defs)?
            .iter()
            .map(syntax::python_string_literal)
            .collect::<Option<BTreeSet<_>>>()?
    } else {
        implicit_exports(defs)?
    };
    let mut used = Vec::new();
    for name in exports {
        let mut read = false;
        for id in identifiers(tree, &name).filter(|id| !label(id)) {
            if binds(&id) {
                return None;
            }
            read |= !imported_name(&id);
        }
        if read {
            used.push(name);
        } else if imported_elsewhere(sources, index, path, &name) {
            return None;
        }
    }
    (!used.is_empty()).then(|| vec![edit(&star, &used.join(", "))])
}

fn module_leaf(module: &Path) -> Option<&str> {
    module.file_stem().and_then(|s| s.to_str()).map(|stem| {
        if stem == "__init__" {
            module
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
                .unwrap_or(stem)
        } else {
            stem
        }
    })
}

pub(crate) fn string_referenced_elsewhere(
    sources: &Sources,
    index: Option<&WorkspaceIndex>,
    path: &Path,
    old: &str,
) -> bool {
    if let Some(idx) = index {
        return idx.has_external_string_ref(path, old);
    }
    sources.iter().any(|(file, caller)| {
        file != path
            && caller.source().contains(old)
            && caller.root().dfs().any(|node| {
                node.kind() == "string"
                    && syntax::python_string_literal(&node).is_some_and(|val| {
                        val.rsplit(['.', ':']).next().unwrap_or(val.as_str()) == old
                    })
            })
    })
}

fn imported_elsewhere(
    sources: &Sources,
    index: Option<&WorkspaceIndex>,
    module: &Path,
    name: &str,
) -> bool {
    let checks_file = |path: &Path, tree: &Root| {
        imports::imported_with(path, tree, |p| sources.contains_key(p))
            .iter()
            .any(|i| {
                i.module == module
                    && (i.name.as_deref() == Some(name)
                        || i.name.is_none() && identifiers(tree, name).any(|n| label(&n)))
            })
            || tree
                .root()
                .dfs()
                .filter(|n| {
                    n.kind() == "import_from_statement"
                        && n.children().any(|c| c.kind() == "wildcard_import")
                })
                .any(|n| {
                    imports::resolve_from_module(path, &n, &|p| sources.contains_key(p)).as_deref()
                        == Some(module)
                })
    };
    if let Some(idx) = index {
        return idx
            .importers_of
            .get(module)
            .into_iter()
            .flatten()
            .filter(|p| p.as_path() != module)
            .any(|path| {
                sources
                    .get(path)
                    .is_some_and(|tree| checks_file(path, tree))
            });
    }
    let mod_leaf = module_leaf(module);
    sources
        .iter()
        .filter(|(p, _)| p.as_path() != module)
        .filter(|(_, tree)| {
            let src = tree.source();
            src.contains(name)
                || src.contains("import *")
                || mod_leaf.is_some_and(|leaf| src.contains(leaf))
        })
        .any(|(path, tree)| checks_file(path, tree))
}

struct RenameTarget<'a> {
    module: &'a Path,
    old: &'a str,
    new: &'a str,
}

fn caller_from_import_edits(
    sources: &Sources,
    index: Option<&WorkspaceIndex>,
    file: &Path,
    tree: &Root,
    target: &RenameTarget<'_>,
    edits: &mut Vec<ByteEdit>,
) -> Option<()> {
    let has_old = tree.source().contains(target.old);
    if !tree.source().contains("from") {
        return Some(());
    }
    for stmt in tree
        .root()
        .dfs()
        .filter(|n| n.kind() == "import_from_statement")
    {
        if imports::resolve_from_module(file, &stmt, &|p| sources.contains_key(p)).as_deref()
            != Some(target.module)
        {
            continue;
        }
        if stmt.children().any(|c| c.kind() == "wildcard_import") {
            return None;
        }
        if !has_old {
            continue;
        }
        for item in stmt.field_children("name") {
            let name = item.field("name").unwrap_or_else(|| item.clone());
            if name.text() != target.old {
                continue;
            }
            if !top(&stmt) || index.map_or_else(|| dynamic(tree), |idx| idx.is_dynamic(file)) {
                return None;
            }
            if item.field("alias").is_none() {
                if collides(tree, target.new, &item.range())
                    || imported_elsewhere(sources, index, file, target.old)
                    || index.map_or_else(|| has_wildcard_import(tree), |idx| idx.is_wildcard(file))
                {
                    return None;
                }
                edits.extend(references(tree, target.old, target.new, &item.range())?);
                export_strings(tree, target.old, target.new, edits)?;
            }
            edits.push(edit(&name, target.new));
        }
    }
    Some(())
}

fn caller_edits(
    sources: &Sources,
    index: Option<&WorkspaceIndex>,
    file: &Path,
    tree: &Root,
    module: &Path,
    old: &str,
    new: &str,
) -> Option<Vec<ByteEdit>> {
    let src = tree.source();
    let has_old = src.contains(old);
    let (has_star, has_dynamic_word) = if let Some(idx) = index {
        (idx.is_wildcard(file), idx.is_dynamic(file))
    } else {
        (
            src.contains("import *"),
            src.contains("eval")
                || src.contains("exec")
                || src.contains("locals")
                || src.contains("globals")
                || src.contains("vars"),
        )
    };
    if !has_old && !has_star && !has_dynamic_word {
        return Some(Vec::new());
    }
    let mut edits = Vec::new();
    let target = RenameTarget { module, old, new };
    if has_old || has_star {
        caller_from_import_edits(sources, index, file, tree, &target, &mut edits)?;
    }
    let mut resolved_members = BTreeSet::new();
    if (has_old || has_dynamic_word) && module_leaf(module).is_none_or(|leaf| src.contains(leaf)) {
        for i in imports::imported_with(file, tree, |p| sources.contains_key(p))
            .iter()
            .filter(|i| i.module == module && i.name.is_none())
        {
            if index.map_or_else(|| dynamic(tree), |idx| idx.is_dynamic(file))
                || (has_old
                    && tree
                        .root()
                        .dfs()
                        .any(|n| syntax::python_string_literal(&n).as_deref() == Some(old)))
            {
                return None;
            }
            if !has_old {
                continue;
            }
            let head = i.bound.split('.').next()?;
            if identifiers(tree, head)
                .any(|n| binds(&n) && (!imported_name(&n) || n.start_pos().line() + 1 != i.line))
            {
                return None;
            }
            for n in identifiers(tree, old).filter(|n| {
                n.parent().is_some_and(|p| {
                    p.kind() == "attribute"
                        && p.field("object").is_some_and(|obj| obj.text() == i.bound)
                }) && label(n)
            }) {
                if i.scope != imports::ImportScope::TopLevel {
                    return None;
                }
                let attr = n.parent()?;
                if attr.parent().is_some_and(|p| {
                    p.kind() == "delete_statement"
                        || p.field("left")
                            .is_some_and(|left| left.range() == attr.range())
                }) {
                    return None;
                }
                resolved_members.insert(n.range().start);
                edits.push(edit(&n, new));
            }
        }
    }
    if has_old
        && identifiers(tree, old).any(|n| {
            n.parent().is_some_and(|p| p.kind() == "attribute")
                && label(&n)
                && !resolved_members.contains(&n.range().start)
        })
    {
        return None;
    }
    Some(edits)
}
