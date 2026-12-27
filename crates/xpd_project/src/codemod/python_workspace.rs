//! The fixes of the `python/*` rules that change callers in other files, and the index of a
//! workspace that finds those callers.
//!
//! [`plan_with_index`] plans one finding. It refuses a finding when any file could still use the
//! old name in a way that the edits do not cover.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use xpd_fix::edit::line_start;
use xpd_graph::ImportScope;
use xpd_python::module_facts::{RawImport, extract_module_facts};
use xpd_python::query::{code_children, is_docstring, is_parameter_name, python_string_literal};
use xpd_python::{PyNode, SynField, SynKind, SyntaxView};
use xpd_wire::Position;

use super::files::{ByteEdit, is_python_or_stub, is_stub, is_valid_python_identifier};
use super::imports::{from_statements, from_target, imports_of, is_wildcard};
pub use super::names::{
    binds, dynamic, identifiers, imported_name, label, literal_exports, reflective, top,
};
use super::names::{
    exported_names, import_around, is_pattern_member, is_pattern_read, is_scope_reader, is_text,
    top_statement,
};

/// A Python file and the syntax tree of its text.
#[derive(Debug)]
pub struct ParsedPythonFile {
    source: String,
    view: SyntaxView,
    imports: OnceLock<Vec<RawImport>>,
}

impl ParsedPythonFile {
    pub fn parse(source: impl Into<String>) -> Self {
        let source = source.into();
        Self {
            view: SyntaxView::parse(&source),
            source,
            imports: OnceLock::new(),
        }
    }

    pub fn root(&self) -> PyNode<'_> {
        self.view.root(&self.source)
    }

    /// The node a workspace fix can start from at the exact byte range of a finding.
    pub fn finding(&self, range: &Range<usize>) -> Option<PyNode<'_>> {
        self.root()
            .spanning(range)
            .find(|node| is_finding(node.kind()))
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    /// The imports as they are written, before anything looks for their modules.
    pub(super) fn imports(&self) -> &[RawImport] {
        self.imports.get_or_init(|| {
            if self.source.contains("import") {
                extract_module_facts(&self.source).imports
            } else {
                Vec::new()
            }
        })
    }
}

/// The files of a workspace by their absolute paths.
pub type Sources = BTreeMap<PathBuf, ParsedPythonFile>;
/// The edits of a codemod by the absolute path of the file they change.
pub type Edits = BTreeMap<PathBuf, Vec<ByteEdit>>;

/// The folder whose files a codemod of `paths` has to read: `workspace_root` when it holds them
/// all, or else the folder above their outermost common package.
pub fn project_root(workspace_root: &Path, paths: &[PathBuf]) -> Result<PathBuf> {
    let mut roots = paths
        .iter()
        .map(|path| fs::canonicalize(workspace_root.join(path)))
        .collect::<std::io::Result<Vec<_>>>()?;
    let first = roots.pop().context("missing workspace path")?;
    let directory = if first.is_file() {
        first.parent().context("missing parent directory")?
    } else {
        &first
    };
    let common = directory
        .ancestors()
        .find(|folder| roots.iter().all(|other| other.starts_with(folder)))
        .context("paths must share a workspace")?;
    let root = if common.starts_with(workspace_root) {
        workspace_root
    } else {
        common
            .ancestors()
            .find(|folder| !folder.join("__init__.py").is_file())
            .unwrap_or(common)
    };
    ensure!(
        root.parent().is_some(),
        "workspace paths must share a project directory"
    );
    Ok(root.to_owned())
}

/// Writes `replacement` over `node`.
pub fn edit(node: PyNode<'_>, replacement: &str) -> ByteEdit {
    let Range { start, end } = node.range();
    ByteEdit {
        start,
        end,
        replacement: replacement.to_owned(),
    }
}

/// Replaces the text of the string literal `node` and keeps its prefix and its quotes.
pub fn replace_string_content(node: PyNode<'_>, new: &str) -> Option<ByteEdit> {
    let part = |kind| node.children().find(|child| child.kind() == kind);
    let start = part(SynKind::StringStart)?.range().end;
    let end = part(SynKind::StringEnd)?.range().start;
    (start <= end).then(|| ByteEdit {
        start,
        end,
        replacement: new.to_owned(),
    })
}

/// Whether a module-level name `new` would meet a variable of the module `root` that has this
/// name already. Uses that start inside `except` do not count.
pub fn collides(root: PyNode<'_>, new: &str, except: &Range<usize>) -> bool {
    identifiers(root, new).any(|node| is_collision(node, except))
}

fn is_collision(identifier: PyNode<'_>, except: &Range<usize>) -> bool {
    !except.contains(&identifier.range().start)
        && !label(identifier)
        && (!imported_name(identifier) || binds(identifier))
}

/// Whether the module `root` binds `new` once, at its top level, so that `new` means the same
/// everywhere in the file. With `before`, the binding must start before that byte.
pub fn stable_target(root: PyNode<'_>, new: &str, before: Option<usize>) -> bool {
    let mut bindings = identifiers(root, new).filter(|node| binds(*node));
    let (Some(binding), None) = (bindings.next(), bindings.next()) else {
        return false;
    };
    if before.is_some_and(|end| binding.range().start >= end) || is_parameter_name(binding) {
        return false;
    }
    binding
        .ancestors()
        .take_while(|around| around.kind() != SynKind::Block)
        .any(|around| {
            top(around)
                && matches!(
                    around.kind(),
                    SynKind::ExpressionStatement
                        | SynKind::FunctionDefinition
                        | SynKind::ClassDefinition
                        | SynKind::DecoratedDefinition
                        | SynKind::ImportStatement
                        | SynKind::ImportFromStatement
                )
        })
}

/// Whether a string outside `module` ends in the name `old`, as `"pkg.orders:load"` does.
pub fn string_referenced_elsewhere(index: &WorkspaceIndex, module: &Path, old: &str) -> bool {
    index
        .string_refs
        .get(old)
        .is_some_and(|files| files.iter().any(|file| file != module))
}

/// What the index knows about one file.
struct FileIndexEntry {
    targets: BTreeSet<PathBuf>,
    members: BTreeSet<String>,
    string_refs: BTreeSet<String>,
    is_dynamic: bool,
    has_wildcard: bool,
}

impl FileIndexEntry {
    fn new(file: &Path, parsed: &ParsedPythonFile, sources: &Sources) -> Self {
        let root = parsed.root();
        let mut entry = Self {
            targets: imports_of(file, parsed, sources)
                .into_iter()
                .map(|import| import.target)
                .collect(),
            members: BTreeSet::new(),
            string_refs: BTreeSet::new(),
            is_dynamic: root.error_count() > 0,
            has_wildcard: false,
        };
        for node in root.dfs() {
            match node.kind() {
                SynKind::ImportFromStatement => {
                    entry.targets.extend(from_target(file, node, sources));
                }
                SynKind::WildcardImport => entry.has_wildcard = true,
                SynKind::Identifier => {
                    entry.is_dynamic |= is_scope_reader(node.text());
                    if is_member(node) {
                        entry.members.insert(node.text().to_owned());
                    }
                }
                SynKind::String => {
                    if let Some(text) = python_string_literal(node) {
                        let leaf = string_leaf(&text);
                        if !leaf.is_empty() && leaf.chars().all(|c| c == '_' || c.is_alphanumeric())
                        {
                            entry.string_refs.insert(leaf.to_owned());
                        }
                    }
                }
                _ => {}
            }
        }
        entry
    }
}

fn string_leaf(text: &str) -> &str {
    text.rsplit(['.', ':']).next().unwrap_or(text)
}

/// Whether the identifier is `b` in `a.b`, also in a pattern.
fn is_member(identifier: PyNode<'_>) -> bool {
    identifier.is_field(SynField::Attribute) || is_pattern_member(identifier)
}

/// Which files of a workspace import a module, or use a name as a member or in a string.
pub struct WorkspaceIndex {
    entries: BTreeMap<PathBuf, FileIndexEntry>,
    importers_of: BTreeMap<PathBuf, BTreeSet<PathBuf>>,
    member_files: BTreeMap<String, BTreeSet<PathBuf>>,
    string_refs: BTreeMap<String, BTreeSet<PathBuf>>,
}

impl WorkspaceIndex {
    pub fn build(sources: &Sources) -> Self {
        let entries: Vec<_> = sources
            .par_iter()
            .map(|(file, parsed)| (file, FileIndexEntry::new(file, parsed, sources)))
            .collect();
        let mut index = Self {
            entries: BTreeMap::new(),
            importers_of: BTreeMap::new(),
            member_files: BTreeMap::new(),
            string_refs: BTreeMap::new(),
        };
        for (file, entry) in entries {
            index.insert(file, entry);
        }
        index
    }

    fn insert(&mut self, file: &Path, entry: FileIndexEntry) {
        fn add<K: Ord + Clone>(
            files_of: &mut BTreeMap<K, BTreeSet<PathBuf>>,
            keys: &BTreeSet<K>,
            file: &Path,
        ) {
            for key in keys {
                files_of
                    .entry(key.clone())
                    .or_default()
                    .insert(file.to_owned());
            }
        }
        add(&mut self.importers_of, &entry.targets, file);
        add(&mut self.member_files, &entry.members, file);
        add(&mut self.string_refs, &entry.string_refs, file);
        self.entries.insert(file.to_owned(), entry);
    }

    /// Reads `file` again after its text changed, or forgets it when `sources` no longer has it.
    pub fn reindex_file(&mut self, file: &Path, sources: &Sources) {
        fn drop_file<K: Ord>(
            files_of: &mut BTreeMap<K, BTreeSet<PathBuf>>,
            keys: &BTreeSet<K>,
            file: &Path,
        ) {
            for key in keys {
                if let Some(files) = files_of.get_mut(key) {
                    files.remove(file);
                }
            }
        }
        if let Some(entry) = self.entries.remove(file) {
            drop_file(&mut self.importers_of, &entry.targets, file);
            drop_file(&mut self.member_files, &entry.members, file);
            drop_file(&mut self.string_refs, &entry.string_refs, file);
        }
        if let Some(parsed) = sources.get(file) {
            self.insert(file, FileIndexEntry::new(file, parsed, sources));
        }
    }

    /// The files whose imports resolve to `module`.
    pub fn importers(&self, module: &Path) -> impl Iterator<Item = &PathBuf> {
        self.importers_of.get(module).into_iter().flatten()
    }

    fn is_dynamic(&self, file: &Path) -> bool {
        self.entries.get(file).is_some_and(|entry| entry.is_dynamic)
    }

    fn has_wildcard(&self, file: &Path) -> bool {
        self.entries
            .get(file)
            .is_some_and(|entry| entry.has_wildcard)
    }

    /// Whether any file reads a member `name`, as `__value__` of a `type` alias.
    fn reads_member(&self, name: &str) -> bool {
        self.member_files
            .get(name)
            .is_some_and(|files| !files.is_empty())
    }

    /// The files that can use `old` of `module`: those that import the module, and those that read
    /// a member with this name from anything.
    fn candidate_callers(&self, module: &Path, old: &str) -> BTreeSet<&PathBuf> {
        let readers = self.member_files.get(old).into_iter().flatten();
        self.importers(module).chain(readers).collect()
    }
}

/// The Python files of one check run, parsed once for every pass that needs them.
#[derive(Debug)]
pub struct ParsedPythonWorkspace {
    pub canon_root: PathBuf,
    pub sources: Sources,
    /// The path that the run shows for each absolute path.
    pub shown_by_abs: HashMap<PathBuf, PathBuf>,
    pub abs_by_shown: HashMap<PathBuf, PathBuf>,
}

impl ParsedPythonWorkspace {
    /// Includes importers in stubs that a directory scan leaves out of its lint targets.
    pub fn read_stub_importers(&mut self) -> Result<()> {
        let paths =
            crate::discovery::files_under(&self.canon_root, &[PathBuf::from(".")], is_stub)?;
        for shown in paths {
            let path = self.canon_root.join(&shown);
            if !self.sources.contains_key(&path)
                && let Ok(text) = fs::read_to_string(&path)
            {
                self.shown_by_abs.insert(path.clone(), shown.clone());
                self.abs_by_shown.insert(shown, path.clone());
                self.sources.insert(path, ParsedPythonFile::parse(text));
            }
        }
        Ok(())
    }

    /// The absolute path of the file that the run shows as `shown`, which is relative to `root`.
    pub fn absolute(&self, root: &Path, shown: &Path) -> PathBuf {
        self.abs_by_shown.get(shown).cloned().unwrap_or_else(|| {
            fs::canonicalize(root.join(shown)).unwrap_or_else(|_| self.canon_root.join(shown))
        })
    }
}

/// Parses the Python modules of `files`, which are relative to `root`. `sources` holds the text of
/// each file, or `None` for one that cannot be read.
pub fn parse_python_workspace(
    root: &Path,
    files: &[PathBuf],
    sources: &[Option<String>],
) -> ParsedPythonWorkspace {
    let canon_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let modules: Vec<(&PathBuf, &str)> = files
        .iter()
        .zip(sources)
        .filter(|(shown, _)| is_python_or_stub(shown))
        .filter_map(|(shown, source)| Some((shown, source.as_deref()?)))
        .collect();
    let parsed: Vec<(PathBuf, &PathBuf, ParsedPythonFile)> = modules
        .into_par_iter()
        .with_max_len(1)
        .map(|(shown, source)| {
            let absolute =
                fs::canonicalize(root.join(shown)).unwrap_or_else(|_| canon_root.join(shown));
            (absolute, shown, ParsedPythonFile::parse(source))
        })
        .collect();
    let mut workspace = ParsedPythonWorkspace {
        canon_root,
        sources: Sources::new(),
        shown_by_abs: HashMap::with_capacity(parsed.len()),
        abs_by_shown: HashMap::with_capacity(parsed.len()),
    };
    for (absolute, shown, file) in parsed {
        workspace
            .shown_by_abs
            .insert(absolute.clone(), shown.clone());
        workspace
            .abs_by_shown
            .insert(shown.clone(), absolute.clone());
        workspace.sources.insert(absolute, file);
    }
    workspace
}

/// What every plan for one file asks about it, from one walk over its tree.
pub struct FilePlanCache<'a> {
    root: PyNode<'a>,
    is_dynamic: bool,
    wildcard_count: usize,
    identifiers: HashMap<&'a str, Vec<PyNode<'a>>>,
    strings: Vec<PyNode<'a>>,
    exports_line: OnceCell<Option<String>>,
    literal_exports: OnceCell<Option<Vec<PyNode<'a>>>>,
}

impl<'a> FilePlanCache<'a> {
    /// Reads the module `root`.
    pub fn new(root: PyNode<'a>) -> Self {
        let mut cache = Self {
            root,
            is_dynamic: root.error_count() > 0,
            wildcard_count: 0,
            identifiers: HashMap::new(),
            strings: Vec::new(),
            exports_line: OnceCell::new(),
            literal_exports: OnceCell::new(),
        };
        for node in root.dfs() {
            match node.kind() {
                SynKind::Identifier => {
                    cache.is_dynamic |= is_scope_reader(node.text());
                    cache.identifiers.entry(node.text()).or_default().push(node);
                }
                SynKind::WildcardImport => cache.wildcard_count += 1,
                SynKind::String => cache.strings.push(node),
                _ => {}
            }
        }
        cache
    }

    fn named(&self, name: &str) -> &[PyNode<'a>] {
        self.identifiers.get(name).map_or(&[], Vec::as_slice)
    }

    fn has_all(&self) -> bool {
        !self.named("__all__").is_empty()
    }

    fn collides(&self, new: &str, except: &Range<usize>) -> bool {
        self.named(new)
            .iter()
            .any(|node| is_collision(*node, except))
    }

    /// Renames every read of `old` that starts outside `except`. `None` when anything there binds
    /// `old` again.
    fn references(&self, old: &str, new: &str, except: &Range<usize>) -> Option<Vec<ByteEdit>> {
        let mut edits = Vec::new();
        for &node in self.named(old) {
            if except.contains(&node.range().start) || label(node) {
                continue;
            }
            if binds(node) {
                return None;
            }
            if !imported_name(node) {
                edits.push(edit(node, new));
            }
        }
        Some(edits)
    }

    /// Renames `old` in `__all__`. `None` when another string mentions `old`, or when `__all__` is
    /// no plain list.
    fn export_strings(&self, old: &str, new: &str) -> Option<Vec<ByteEdit>> {
        let exports: &[PyNode<'a>] = if self.has_all() {
            self.literal_exports
                .get_or_init(|| literal_exports(self.root))
                .as_deref()?
        } else {
            &[]
        };
        let mentions = |node: &PyNode<'_>| {
            node.text()
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .any(|word| word == old)
        };
        self.strings
            .iter()
            .filter(|node| mentions(node))
            .map(|node| {
                let is_export = exports.contains(node) && is_text(*node, old);
                is_export
                    .then(|| replace_string_content(*node, new))
                    .flatten()
            })
            .collect()
    }

    /// An `__all__` that lists what the module exports without one.
    fn exports_line(&self) -> Option<&str> {
        self.exports_line
            .get_or_init(|| {
                let names: Vec<String> = implicit_exports(self.root)?
                    .iter()
                    .map(|name| format!("\"{name}\""))
                    .collect();
                Some(format!("\n__all__ = [{}]\n", names.join(", ")))
            })
            .as_deref()
    }
}

/// Whether the edits of the finding `node` of `python/<rule>` can be planned when only its own
/// file is known. Other files can still refuse them.
pub fn can_plan_locally_cached(rule: &str, node: PyNode<'_>, cache: &FilePlanCache<'_>) -> bool {
    if cache.is_dynamic {
        return false;
    }
    if rule == "wildcard-import" {
        is_lone_wildcard(node, cache)
    } else {
        rename_locally(rule, node, cache).is_some()
    }
}

/// A finding of a `python/*` rule whose fix can change other files.
#[derive(Debug, Clone, Copy)]
pub struct WorkspaceFixSite<'a> {
    /// The path that the run shows for the file.
    pub file: &'a Path,
    /// The name of the rule without its pack.
    pub rule: &'a str,
    pub position: Option<Position>,
}

/// Whether the fix of each of `sites` can be planned against the whole workspace, in the order of
/// `sites`. A caller that offers a fix for a site with `false` has to offer a plan instead.
pub fn reconcile_workspace_fixes_parsed(
    root: &Path,
    workspace: &ParsedPythonWorkspace,
    sites: &[WorkspaceFixSite<'_>],
) -> Vec<bool> {
    let mut feasible = vec![false; sites.len()];
    let mut by_file: BTreeMap<PathBuf, Vec<usize>> = BTreeMap::new();
    for (place, site) in sites.iter().enumerate() {
        by_file
            .entry(workspace.absolute(root, site.file))
            .or_default()
            .push(place);
    }
    if by_file.is_empty() {
        return feasible;
    }
    let index = WorkspaceIndex::build(&workspace.sources);
    let planned: Vec<usize> = by_file
        .into_par_iter()
        .flat_map_iter(|(path, places): (PathBuf, Vec<usize>)| {
            let cache = (workspace.sources.get(&path)).map(|file| FilePlanCache::new(file.root()));
            let plans = |place: usize| {
                let cache = cache.as_ref()?;
                let node = finding_at(cache.root, sites[place].position?)?;
                let context = PlanContext {
                    sources: &workspace.sources,
                    index: &index,
                    path: &path,
                    file: cache,
                };
                context.plan(sites[place].rule, node)
            };
            places
                .into_iter()
                .filter(|place| plans(*place).is_some())
                .collect::<Vec<_>>()
        })
        .collect();
    for place in planned {
        feasible[place] = true;
    }
    feasible
}

/// The outermost node at `position` that a workspace fix can start from. Columns count characters.
fn finding_at(root: PyNode<'_>, position: Position) -> Option<PyNode<'_>> {
    let source = root.source();
    let line_start: usize = source
        .split_inclusive('\n')
        .take(position.line.checked_sub(1)?)
        .map(str::len)
        .sum();
    let (column, _) = source[line_start..]
        .char_indices()
        .nth(position.column.checked_sub(1)?)?;
    let start = line_start + column;
    root.within(&(start..start + 1))
        .find(|node| is_finding(node.kind()))
}

fn is_finding(kind: SynKind) -> bool {
    matches!(
        kind,
        SynKind::AliasedImport
            | SynKind::Assignment
            | SynKind::TypeAliasStatement
            | SynKind::FunctionDefinition
            | SynKind::ClassDefinition
            | SynKind::ImportFromStatement
    )
}

/// The edits that fix the finding `node` of `python/<rule>` in the file `path`, or `None` when they
/// could change what the workspace does. Without an `index` this builds one.
pub fn plan_with_index(
    sources: &Sources,
    index: Option<&WorkspaceIndex>,
    path: &Path,
    rule: &str,
    node: PyNode<'_>,
) -> Option<Edits> {
    let built;
    let index = if let Some(index) = index {
        index
    } else {
        built = WorkspaceIndex::build(sources);
        &built
    };
    let context = PlanContext {
        sources,
        index,
        path,
        file: &FilePlanCache::new(node.root()),
    };
    context.plan(rule, node)
}

/// The names of a planned rename and its edits in the file of the finding.
struct LocalRename {
    old: String,
    new: String,
    edits: Vec<ByteEdit>,
}

/// The file of a finding and the workspace around it.
struct PlanContext<'a> {
    sources: &'a Sources,
    index: &'a WorkspaceIndex,
    path: &'a Path,
    file: &'a FilePlanCache<'a>,
}

impl PlanContext<'_> {
    fn plan(&self, rule: &str, node: PyNode<'_>) -> Option<Edits> {
        if self.file.is_dynamic {
            return None;
        }
        if rule == "wildcard-import" {
            let edits = vec![self.explicit_import(node)?];
            return Some(Edits::from([(self.path.to_owned(), edits)]));
        }
        let LocalRename { old, new, edits } = rename_locally(rule, node, self.file)?;
        if string_referenced_elsewhere(self.index, self.path, &old)
            || node.kind() == SynKind::TypeAliasStatement && self.index.reads_member("__value__")
        {
            return None;
        }
        let mut changes = Edits::from([(self.path.to_owned(), edits)]);
        if rule == "import-alias" {
            return (!self.is_imported_elsewhere(self.path, &old)).then_some(changes);
        }
        for file in self.index.candidate_callers(self.path, &old) {
            let edits = self.caller_edits(file, &old, &new)?;
            if !edits.is_empty() {
                changes.entry(file.clone()).or_default().extend(edits);
            }
        }
        Some(changes)
    }

    /// Lists the names that the file reads from the `*` import `node`.
    fn explicit_import(&self, node: PyNode<'_>) -> Option<ByteEdit> {
        if !is_lone_wildcard(node, self.file) {
            return None;
        }
        let star = node
            .children()
            .find(|child| child.kind() == SynKind::WildcardImport)?;
        let module = from_target(self.path, node, self.sources)?;
        let definitions = self.sources.get(&module)?.root();
        if dynamic(definitions) {
            return None;
        }
        let exports = if identifiers(definitions, "__all__").next().is_some() {
            exported_names(definitions)?
        } else {
            implicit_exports(definitions)?
        };
        let mut used = Vec::new();
        for name in exports {
            let mut is_read = false;
            for &identifier in self.file.named(&name) {
                if label(identifier) {
                    continue;
                }
                if binds(identifier) {
                    return None;
                }
                is_read |= !imported_name(identifier);
            }
            if is_read {
                used.push(name);
            } else if self.is_imported_elsewhere(self.path, &name) {
                return None;
            }
        }
        (!used.is_empty()).then(|| edit(star, &used.join(", ")))
    }

    /// Whether another file can take `name` from `module`: by its name, as a member of the module,
    /// or through a wildcard import.
    fn is_imported_elsewhere(&self, module: &Path, name: &str) -> bool {
        self.index
            .importers(module)
            .filter(|file| *file != module)
            .filter_map(|file| Some((file, self.sources.get(file)?)))
            .any(|(file, parsed)| {
                let root = parsed.root();
                imports_of(file, parsed, self.sources)
                    .iter()
                    .filter(|import| import.target == module)
                    .any(|import| match &import.name {
                        Some(taken) => taken == name,
                        None => identifiers(root, name).any(label),
                    })
                    || from_statements(root)
                        .filter(|statement| is_wildcard(*statement))
                        .any(|statement| {
                            from_target(file, statement, self.sources).as_deref() == Some(module)
                        })
            })
    }

    /// The edits that make `file` use `new` for the `old` of the finding's module.
    fn caller_edits(&self, file: &Path, old: &str, new: &str) -> Option<Vec<ByteEdit>> {
        let Some(parsed) = self.sources.get(file) else {
            return Some(Vec::new());
        };
        let has_old = parsed.source().contains(old);
        let is_dynamic = self.index.is_dynamic(file);
        let mut edits = Vec::new();
        if has_old || self.index.has_wildcard(file) {
            edits.extend(self.edits_of_from_imports(file, parsed, old, new)?);
        }
        let mut renamed_members = BTreeSet::new();
        if has_old || is_dynamic {
            for member in self.renamed_members(file, parsed, old)? {
                renamed_members.insert(member.range().start);
                edits.push(edit(member, new));
            }
        }
        let is_unresolved =
            |node: PyNode<'_>| is_member(node) && !renamed_members.contains(&node.range().start);
        (!identifiers(parsed.root(), old).any(is_unresolved)).then_some(edits)
    }

    fn edits_of_from_imports(
        &self,
        file: &Path,
        parsed: &ParsedPythonFile,
        old: &str,
        new: &str,
    ) -> Option<Vec<ByteEdit>> {
        let mut edits = Vec::new();
        let cache = OnceCell::new();
        for statement in from_statements(parsed.root()) {
            if from_target(file, statement, self.sources).as_deref() != Some(self.path) {
                continue;
            }
            if is_wildcard(statement) {
                return None;
            }
            for item in statement.field_children(SynField::Name) {
                let name = item.field(SynField::Name).unwrap_or(item);
                if name.text() != old {
                    continue;
                }
                let cache = cache.get_or_init(|| FilePlanCache::new(parsed.root()));
                if !top(statement) || cache.is_dynamic {
                    return None;
                }
                edits.push(edit(name, new));
                if item.field(SynField::Alias).is_some() {
                    continue;
                }
                if cache.collides(new, &item.range())
                    || cache.wildcard_count > 0
                    || self.is_imported_elsewhere(file, old)
                {
                    return None;
                }
                edits.extend(cache.references(old, new, &item.range())?);
                edits.extend(cache.export_strings(old, new)?);
            }
        }
        Some(edits)
    }

    /// The `old` of each `module.old` in `file`, which can import the finding's module under several
    /// names. `None` when the file could reach `old` in another way.
    fn renamed_members<'t>(
        &self,
        file: &Path,
        parsed: &'t ParsedPythonFile,
        old: &str,
    ) -> Option<Vec<PyNode<'t>>> {
        let root = parsed.root();
        let mut members = Vec::new();
        for import in imports_of(file, parsed, self.sources) {
            if import.target != self.path || import.name.is_some() {
                continue;
            }
            if self.index.is_dynamic(file) || root.dfs().any(|node| is_text(node, old)) {
                return None;
            }
            let head = import.bound.split('.').next()?;
            let is_rebound = |node: PyNode<'_>| {
                let is_this_import =
                    || import_around(node).is_some_and(|statement| statement.line() == import.line);
                is_pattern_read(node) || binds(node) && !is_this_import()
            };
            if identifiers(root, head).any(is_rebound) {
                return None;
            }
            for member in identifiers(root, old).filter(|node| is_member(*node)) {
                let attribute = member.parent()?;
                let is_of_module = attribute
                    .field(SynField::Object)
                    .is_some_and(|object| object.text() == import.bound);
                if !is_of_module {
                    continue;
                }
                if import.scope != ImportScope::TopLevel || is_mutated(attribute) {
                    return None;
                }
                members.push(member);
            }
        }
        Some(members)
    }
}

/// Whether a statement assigns to or deletes the attribute `node`. The left side of an operator
/// counts too.
pub(super) fn is_mutated(attribute: PyNode<'_>) -> bool {
    attribute.is_field(SynField::Left)
        || attribute
            .parent()
            .is_some_and(|parent| parent.kind() == SynKind::DeleteStatement)
}

/// Whether `node` is a top-level `from a import *` that no other wildcard import and no `__all__`
/// makes ambiguous.
fn is_lone_wildcard(node: PyNode<'_>, file: &FilePlanCache<'_>) -> bool {
    node.kind() == SynKind::ImportFromStatement
        && is_wildcard(node)
        && top(node)
        && file.wildcard_count == 1
        && !file.has_all()
}

fn rename_locally(rule: &str, node: PyNode<'_>, file: &FilePlanCache<'_>) -> Option<LocalRename> {
    if file.wildcard_count > 0 {
        return None;
    }
    let kind = node.kind();
    match rule {
        "import-alias" if kind == SynKind::AliasedImport => remove_import_alias(node, file),
        "symbol-alias" => replace_definition(node, symbol_alias_target(node)?, true, file),
        "pass-through-function" if kind == SynKind::FunctionDefinition => {
            replace_definition(node, forwarding_target(node)?, false, file)
        }
        "module-private-name"
            if matches!(
                kind,
                SynKind::Assignment | SynKind::FunctionDefinition | SynKind::ClassDefinition
            ) =>
        {
            publish_definition(node, file)
        }
        _ => None,
    }
}

/// Imports the name of the aliased import `node` without its alias.
fn remove_import_alias(node: PyNode<'_>, file: &FilePlanCache<'_>) -> Option<LocalRename> {
    let old = node.field(SynField::Alias)?.text();
    let new = node.field(SynField::Name)?.text();
    if !top(node.parent()?) || new.contains('.') || new == old || file.collides(new, &node.range())
    {
        return None;
    }
    let mut edits = file.references(old, new, &node.range())?;
    edits.push(edit(node, new));
    edits.extend(file.export_strings(old, new)?);
    Some(LocalRename {
        old: old.to_owned(),
        new: new.to_owned(),
        edits,
    })
}

/// The name that the assignment, type alias or definition `node` binds.
fn defined_name(node: PyNode<'_>) -> Option<PyNode<'_>> {
    let name = node
        .field(SynField::Left)
        .or_else(|| node.field(SynField::Name))?;
    sole_identifier(name)
}

/// `node` when it is an identifier, or the identifier that is all of the annotation `node`.
fn sole_identifier(node: PyNode<'_>) -> Option<PyNode<'_>> {
    let named = if node.kind() == SynKind::Type {
        node.child(0)?
    } else {
        node
    };
    (named.kind() == SynKind::Identifier).then_some(named)
}

/// Deletes the definition `node` and uses `new` where it was read. With `is_value`, the file reads
/// `new` while it loads, so `new` must have its value before the definition.
fn replace_definition(
    node: PyNode<'_>,
    new: &str,
    is_value: bool,
    file: &FilePlanCache<'_>,
) -> Option<LocalRename> {
    let statement = top_statement(node)?;
    let old = defined_name(node)?.text();
    let span = statement.range();
    if new == old || !stable_target(file.root, new, is_value.then_some(span.start)) {
        return None;
    }
    let mut edits = file.references(old, new, &span)?;
    edits.push(delete_statement(statement)?);
    edits.extend(file.export_strings(old, new)?);
    Some(LocalRename {
        old: old.to_owned(),
        new: new.to_owned(),
        edits,
    })
}

/// Removes the leading underscore of the name that `node` defines. A module without `__all__`
/// gets one that lists what it exported before.
fn publish_definition(node: PyNode<'_>, file: &FilePlanCache<'_>) -> Option<LocalRename> {
    let is_decorated = node
        .parent()
        .is_some_and(|parent| parent.kind() == SynKind::DecoratedDefinition);
    if is_decorated || top_statement(node).is_none() {
        return None;
    }
    let name = defined_name(node)?;
    let old = name.text();
    let new = old.strip_prefix('_')?;
    if new.starts_with('_') || !is_assignable(new) || file.collides(new, &name.range()) {
        return None;
    }
    let mut edits = file.references(old, new, &name.range())?;
    edits.push(edit(name, new));
    if !file.has_all() {
        let end = file.root.source().len();
        edits.push(ByteEdit {
            start: end,
            end,
            replacement: file.exports_line()?.to_owned(),
        });
    }
    edits.extend(file.export_strings(old, new)?);
    Some(LocalRename {
        old: old.to_owned(),
        new: new.to_owned(),
        edits,
    })
}

fn is_assignable(name: &str) -> bool {
    if name.is_ascii() {
        is_valid_python_identifier(name)
    } else {
        xpd_python::parses_python(&format!("{name} = None\n"))
    }
}

/// Deletes `statement` with its line. `None` when other code shares the line.
fn delete_statement(statement: PyNode<'_>) -> Option<ByteEdit> {
    let source = statement.source();
    let Range { start, end } = statement.range();
    let rest = source[end..].split_inclusive('\n').next().unwrap_or("");
    let trailing = rest.trim();
    if line_start(source, start) != start || !trailing.is_empty() && !trailing.starts_with('#') {
        return None;
    }
    Some(ByteEdit {
        start,
        end: end + rest.len(),
        replacement: String::new(),
    })
}

/// The name that the assignment, type alias or empty subclass `node` only repeats.
fn symbol_alias_target(node: PyNode<'_>) -> Option<&str> {
    match node.kind() {
        SynKind::Assignment | SynKind::TypeAliasStatement => {
            sole_identifier(node.field(SynField::Right)?).map(PyNode::text)
        }
        SynKind::ClassDefinition => {
            let mut bases = code_children(node.field(SynField::Superclasses)?);
            let (Some(base), None) = (bases.next(), bases.next()) else {
                return None;
            };
            let mut body = code_children(node.field(SynField::Body)?);
            let (Some(statement), None) = (body.next(), body.next()) else {
                return None;
            };
            let is_empty = statement.kind() == SynKind::PassStatement
                || statement.kind() == SynKind::ExpressionStatement && statement.text() == "...";
            (is_empty && base.kind() == SynKind::Identifier).then(|| base.text())
        }
        _ => None,
    }
}

/// The function that `function` calls with its own parameters, when it does nothing else but warn
/// about its deprecation.
fn forwarding_target(function: PyNode<'_>) -> Option<&str> {
    if function
        .children()
        .any(|child| child.kind() == SynKind::TokenAsync)
    {
        return None;
    }
    let body: Vec<PyNode<'_>> = code_children(function.field(SynField::Body)?)
        .skip_while(|statement| is_docstring(*statement))
        .collect();
    let returned = match body.as_slice() {
        [only] => *only,
        [first, second] if is_deprecation_warning(*first) => *second,
        _ => return None,
    };
    if returned.kind() != SynKind::ReturnStatement {
        return None;
    }
    let call = returned.named_children().next()?;
    let target = call
        .field(SynField::Function)
        .filter(|callee| callee.kind() == SynKind::Identifier)?
        .text();
    let parameters = forwarded_parameters(function)?;
    let arguments = call.field(SynField::Arguments)?.named_children();
    if !arguments.map(PyNode::text).eq(parameters.iter().copied())
        || parameters
            .iter()
            .any(|parameter| parameter.trim_start_matches('*') == target)
    {
        return None;
    }
    let definition = function.root().named_children().find(|statement| {
        statement.kind() == SynKind::FunctionDefinition
            && statement
                .field(SynField::Name)
                .is_some_and(|name| name.text() == target)
    });
    let takes_the_same = definition
        .is_none_or(|definition| forwarded_parameters(definition).as_ref() == Some(&parameters));
    takes_the_same.then_some(target)
}

fn is_deprecation_warning(statement: PyNode<'_>) -> bool {
    let call = statement
        .named_children()
        .next()
        .filter(|call| call.kind() == SynKind::Call);
    let Some(call) = call.filter(|_| statement.kind() == SynKind::ExpressionStatement) else {
        return false;
    };
    let is_warn = xpd_python::query::called_method_name(call) == Some("warn");
    is_warn
        && call.field(SynField::Arguments).is_some_and(|arguments| {
            arguments.dfs().any(|item| {
                item.kind() == SynKind::Identifier
                    && matches!(
                        item.text(),
                        "DeprecationWarning" | "PendingDeprecationWarning"
                    )
            })
        })
}

/// The parameters of `function` as a call that forwards them all writes them. `None` when one has
/// a default or can only be passed in one way.
fn forwarded_parameters(function: PyNode<'_>) -> Option<Vec<&str>> {
    function
        .field(SynField::Parameters)?
        .named_children()
        .map(|parameter| {
            let name = if parameter.kind() == SynKind::TypedParameter {
                parameter.named_children().next()?
            } else {
                parameter
            };
            matches!(
                name.kind(),
                SynKind::Identifier | SynKind::ListSplatPattern | SynKind::DictionarySplatPattern
            )
            .then(|| name.text())
        })
        .collect()
}

/// The public names that `from module import *` takes from the module `root` when it has no
/// `__all__`. `None` when it has top-level code that could bind more.
fn implicit_exports(root: PyNode<'_>) -> Option<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for statement in code_children(root) {
        let node = if statement.kind() == SynKind::DecoratedDefinition {
            statement.field(SynField::Definition)?
        } else {
            statement
        };
        match node.kind() {
            SynKind::FunctionDefinition | SynKind::ClassDefinition => {
                names.insert(node.field(SynField::Name)?.text());
            }
            SynKind::PassStatement => {}
            SynKind::ExpressionStatement => {
                let value = node.named_children().next()?;
                if value.kind() == SynKind::String {
                    continue;
                }
                let target = value.field(SynField::Left)?;
                if value.kind() != SynKind::Assignment
                    || target.kind() != SynKind::Identifier
                    || value.field(SynField::Right)?.kind() == SynKind::Assignment
                {
                    return None;
                }
                names.insert(target.text());
            }
            SynKind::ImportStatement | SynKind::ImportFromStatement if !is_wildcard(node) => {
                for item in node.field_children(SynField::Name) {
                    let bound = item.field(SynField::Alias).unwrap_or(item);
                    names.insert(bound.text().split('.').next()?.trim());
                }
            }
            _ => return None,
        }
    }
    let is_public = |name: &&str| !name.starts_with('_');
    Some(
        names
            .into_iter()
            .filter(is_public)
            .map(str::to_owned)
            .collect(),
    )
}
