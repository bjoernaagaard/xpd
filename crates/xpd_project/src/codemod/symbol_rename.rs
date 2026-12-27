//! Renames of a top-level function or class in every file that uses it, and what somebody who
//! picks the new name has to know.
//!
//! [`plan_workspace_rename_symbol`] refuses a rename that it cannot follow everywhere.
//! [`find_generic_verb_collisions`] and [`collect_rename_symbol_evidence`] only read.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use xpd_graph::{
    EntryPoints, ImportEdge, ImportScope, Zone, classify_file_zone, names_code_from_outside,
};
use xpd_python::query::{is_bound, is_docstring, python_string_literal};
use xpd_python::{PyNode, SynField, SynKind};

use super::files::{ByteEdit, is_python_or_stub, is_valid_python_identifier};
use super::imports::{from_statements, from_target, imports_of, is_wildcard, module_name};
use super::names::{
    binds, definition_in, exported_names, identifiers, import_around, imported_name, is_definition,
    is_name, is_pattern_read, is_text, label, literal_exports, reflective, top,
};
use super::python_workspace::{
    Edits, ParsedPythonFile, ParsedPythonWorkspace, Sources, WorkspaceIndex, edit, is_mutated,
    project_root, replace_string_content,
};
use super::scopes::{Use, enclosing_scopes, is_scope_declaration, resolve_use};
use crate::discovery::{files_under, is_notebook, is_python};

/// Words that say nothing about the domain of a function, so no suggested name uses them.
const VAGUE_DOMAIN_WORDS: &[&str] = &[
    "init", "main", "util", "utils", "helper", "helpers", "common", "misc", "base", "core", "api",
    "lib", "mod", "module", "src", "pkg", "app", "data", "item", "items", "value", "values", "raw",
    "obj", "res", "result", "out", "tmp", "temp", "test", "tests", "run", "read", "write", "load",
    "save", "get", "set", "make", "build", "check", "clean", "parse", "handle", "process", "self",
    "cls", "none", "true", "false",
];

/// Whether the module `root` imports Hamilton, which builds its graph from function names.
fn imports_hamilton(root: PyNode<'_>) -> bool {
    root.children().any(|statement| match statement.kind() {
        SynKind::ImportStatement => statement
            .field_children(SynField::Name)
            .any(|item| item.text().starts_with("hamilton")),
        SynKind::ImportFromStatement => statement
            .field(SynField::ModuleName)
            .is_some_and(|module| module.text().split('.').next() == Some("hamilton")),
        _ => false,
    })
}

/// The functions and classes that the module `root` defines at its top level and exports, each
/// with the line of its `def` or `class`. Names that it only imports are left out.
pub fn public_top_level_definitions(root: PyNode<'_>) -> Vec<(String, usize)> {
    let exported = exported_names(root);
    root.children()
        .filter_map(definition_in)
        .filter_map(|definition| Some((definition.field(SynField::Name)?.text(), definition)))
        .filter(|(name, _)| match &exported {
            Some(names) => names.contains(*name),
            None => !name.starts_with('_'),
        })
        .map(|(name, definition)| (name.to_owned(), definition.line()))
        .collect()
}

/// The name of the top-level function or class of the module `root` whose `def` or `class` is on
/// `line`, counted from 1.
pub fn top_level_def_name_at_line(root: PyNode<'_>, line: usize) -> Option<String> {
    root.children()
        .filter_map(definition_in)
        .find(|definition| definition.line() == line)
        .and_then(|definition| definition.field(SynField::Name))
        .map(|name| name.text().to_owned())
}

fn is_production_path(root: &Path, file: &Path) -> bool {
    classify_file_zone(file.strip_prefix(root).unwrap_or(file)) == Zone::Production
}

/// Where the production code of a workspace defines each public name.
type PublicDefinitions<'a> = BTreeMap<String, Vec<(&'a Path, usize)>>;

fn public_definitions<'a>(root: &Path, sources: &'a Sources) -> PublicDefinitions<'a> {
    let mut definitions = PublicDefinitions::new();
    for (file, parsed) in sources {
        if !is_production_path(root, file) {
            continue;
        }
        for (name, line) in public_top_level_definitions(parsed.root()) {
            definitions.entry(name).or_default().push((file, line));
        }
    }
    definitions
}

/// The other modules that define a public function or class under a name that is too generic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenericVerbCollision {
    pub name: String,
    /// The path that the run shows for each other module and the line of its definition, sorted.
    pub others: Vec<(PathBuf, usize)>,
}

impl GenericVerbCollision {
    /// The sentence that a finding adds to its message.
    pub fn note(&self) -> String {
        let files: Vec<String> = self
            .others
            .iter()
            .map(|(file, _)| file.to_string_lossy().trim_start_matches("./").to_owned())
            .collect();
        format!("Also defined publicly in {}.", files.join(", "))
    }

    /// What a finding says about each of the other definitions.
    pub fn related_message(&self) -> String {
        format!("Also defines public `{}` in workspace", self.name)
    }
}

/// For each of `sites`, the other public definitions of the name that is defined there. A site is
/// a file as the run shows it, relative to `root`, and the line of a top-level definition. `None`
/// when nothing else defines the name.
pub fn find_generic_verb_collisions(
    root: &Path,
    workspace: &ParsedPythonWorkspace,
    sites: &[(&Path, usize)],
) -> Vec<Option<GenericVerbCollision>> {
    if sites.is_empty() {
        return Vec::new();
    }
    let definitions = public_definitions(&workspace.canon_root, &workspace.sources);
    let collision = |shown: &Path, line: usize| {
        let file = workspace.absolute(root, shown);
        let name = top_level_def_name_at_line(workspace.sources.get(&file)?.root(), line)?;
        let mut others: Vec<(PathBuf, usize)> = definitions
            .get(&name)?
            .iter()
            .filter(|(other, _)| *other != file)
            .filter_map(|(other, line)| Some((workspace.shown_by_abs.get(*other)?.clone(), *line)))
            .collect();
        others.sort();
        (!others.is_empty()).then_some(GenericVerbCollision { name, others })
    };
    sites
        .iter()
        .map(|(shown, line)| collision(shown, *line))
        .collect()
}

/// A definition that a plan asks to rename.
#[derive(Debug, Clone, Copy)]
pub struct RenameSite<'a> {
    /// The file, relative to the root of the project.
    pub file: &'a Path,
    /// The bytes of the function or class, or those of its name.
    pub range: &'a Range<usize>,
}

/// Another public definition with the same name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollidingDefinition {
    pub file: String,
    /// The dotted name of the module.
    pub module: Option<String>,
    pub line: usize,
}

/// What helps to pick a new name for a top-level definition. The paths are relative to the root of
/// the project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenameEvidence {
    /// The dotted name of the module that holds the definition.
    pub defining_module: Option<String>,
    pub colliding_definitions: Vec<CollidingDefinition>,
    /// The files that pass the name on, in an `__init__.py` or in their `__all__`.
    pub re_exports: Vec<String>,
    /// The other files that use the definition.
    pub callers: Vec<String>,
    /// Names that are free in the workspace, from the file name and from the callers.
    pub suggested_names: Vec<String>,
}

/// Symbol renames treat stubs as external references because their signatures must stay in sync.
fn rename_files(root: &Path) -> Result<Vec<PathBuf>> {
    files_under(root, &[root.to_owned()], is_python)
}

/// The evidence for each of `sites`. `paths` are the paths of the run, relative to `root`. `None`
/// for a site that is no undecorated top-level function or class of a Python file.
pub fn collect_rename_symbol_evidence(
    root: &Path,
    paths: &[PathBuf],
    sites: &[RenameSite<'_>],
) -> Vec<Option<RenameEvidence>> {
    let nothing = || vec![None; sites.len()];
    if sites.is_empty() {
        return Vec::new();
    }
    let workspace_root = project_root(root, paths).unwrap_or_else(|_| root.to_path_buf());
    let workspace_root = canonical(&workspace_root);
    let project = canonical(root);
    let Ok(files) = rename_files(&workspace_root) else {
        return nothing();
    };
    let sources: Sources = files
        .into_iter()
        .filter_map(|file| {
            let text = fs::read_to_string(&file).ok()?;
            Some((file, ParsedPythonFile::parse(text)))
        })
        .collect();
    let reader = EvidenceReader {
        project: &project,
        sources: &sources,
        index: WorkspaceIndex::build(&sources),
        definitions: public_definitions(&workspace_root, &sources),
    };
    sites
        .iter()
        .map(|site| reader.evidence(&canonical(&root.join(site.file)), site.range))
        .collect()
}

fn canonical(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn relative_display(root: &Path, file: &Path) -> String {
    file.strip_prefix(root)
        .unwrap_or(file)
        .to_string_lossy()
        .replace('\\', "/")
}

/// The function or class of the module `root` that spans `range`, or whose name does.
fn definition_at<'t>(root: PyNode<'t>, range: &Range<usize>) -> Option<PyNode<'t>> {
    root.spanning(range).find_map(|node| {
        let definition = if node.is_field(SynField::Name) {
            node.parent()?
        } else {
            node
        };
        is_definition(definition).then_some(definition)
    })
}

struct EvidenceReader<'a> {
    project: &'a Path,
    sources: &'a Sources,
    index: WorkspaceIndex,
    definitions: PublicDefinitions<'a>,
}

/// Which files use a definition, and the words of the names around those uses.
#[derive(Default)]
struct DefinitionUses {
    callers: BTreeSet<String>,
    re_exports: BTreeSet<String>,
    words: Vec<String>,
}

impl EvidenceReader<'_> {
    fn evidence(&self, file: &Path, range: &Range<usize>) -> Option<RenameEvidence> {
        let root = self.sources.get(file)?.root();
        let definition = definition_at(root, range).filter(|definition| top(*definition))?;
        let old = definition.field(SynField::Name)?.text();
        let colliding_definitions = self
            .definitions
            .get(old)
            .into_iter()
            .flatten()
            .filter(|(other, _)| *other != file)
            .map(|(other, line)| CollidingDefinition {
                file: relative_display(self.project, other),
                module: module_name(other, self.sources),
                line: *line,
            })
            .collect();
        let used = self.callers(file, old);
        Some(RenameEvidence {
            defining_module: module_name(file, self.sources),
            colliding_definitions,
            suggested_names: self.suggested_names(file, root, old, &used.words),
            re_exports: used.re_exports.into_iter().collect(),
            callers: used.callers.into_iter().collect(),
        })
    }

    fn callers(&self, module: &Path, old: &str) -> DefinitionUses {
        let mut found = DefinitionUses::default();
        for file in self.index.importers(module).filter(|file| *file != module) {
            let parsed = &self.sources[file];
            let root = parsed.root();
            let imports: Vec<ImportEdge> = imports_of(file, parsed, self.sources)
                .into_iter()
                .filter(|import| import.target == module)
                .collect();
            let direct: Vec<&str> = imports
                .iter()
                .filter(|import| import.name.as_deref() == Some(old))
                .map(|import| import.bound.as_str())
                .collect();
            let through_module = imports
                .iter()
                .filter(|import| import.name.is_none())
                .map(|import| format!("{}.{old}", import.bound));
            let callees: BTreeSet<String> = direct
                .iter()
                .map(|bound| (*bound).to_owned())
                .chain(through_module)
                .collect();
            let calls_definition = |node: PyNode<'_>| {
                node.kind() == SynKind::Call
                    && node
                        .field(SynField::Function)
                        .is_some_and(|callee| callees.contains(callee.text()))
            };
            if direct.is_empty() && !root.dfs().any(calls_definition) {
                continue;
            }
            let shown = relative_display(self.project, file);
            let passes_on = file.file_name().is_some_and(|name| name == "__init__.py")
                || exported_names(root).is_some_and(|names| names.contains(old));
            if passes_on {
                found.re_exports.insert(shown);
            } else {
                found.callers.insert(shown);
            }
            for bound in direct.into_iter().filter(|bound| *bound != old) {
                collect_domain_words(bound, old, &mut found.words);
            }
            for function in root.dfs() {
                if function.kind() == SynKind::FunctionDefinition
                    && function.dfs().any(calls_definition)
                    && let Some(name) = function.field(SynField::Name)
                {
                    collect_domain_words(name.text(), old, &mut found.words);
                }
            }
        }
        found
    }

    /// Up to five names `verb_word` that no public definition and nothing in the module `root` has.
    fn suggested_names(
        &self,
        file: &Path,
        root: PyNode<'_>,
        verb: &str,
        caller_words: &[String],
    ) -> Vec<String> {
        let stem = file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .map(|stem| stem.trim_start_matches('_').to_ascii_lowercase())
            .filter(|stem| {
                !stem.is_empty() && stem != verb && !VAGUE_DOMAIN_WORDS.contains(&stem.as_str())
            });
        let mut names = Vec::new();
        for word in stem.iter().chain(caller_words) {
            let name = format!("{verb}_{word}");
            if !names.contains(&name)
                && !self.definitions.contains_key(&name)
                && !uses_variable(root, &name)
            {
                names.push(name);
            }
        }
        names.truncate(5);
        names
    }
}

fn collect_domain_words(name: &str, verb: &str, into: &mut Vec<String>) {
    for part in name.split('_') {
        let word = part.to_ascii_lowercase();
        if word.len() >= 3
            && word != verb
            && !VAGUE_DOMAIN_WORDS.contains(&word.as_str())
            && !into.contains(&word)
        {
            into.push(word);
        }
    }
}

/// Whether the module `root` binds or reads a variable `name`. A new global captures a read even
/// when the file does not bind the name, as it does for a builtin.
fn uses_variable(root: PyNode<'_>, name: &str) -> bool {
    identifiers(root, name).any(|node| !label(node))
}

/// Plans the rename of a top-level function or class in every file that uses it. `def_range` holds
/// the bytes of the definition, or those of its name, in the file `def_abs`.
///
/// Refuses when code could use the old name in a way that the edits miss: a decorated or repeated
/// definition, a Hamilton module, a module that imports itself, reflection, an entry point, a mention in a notebook, a stub or a
/// configuration file, a string that names it, or a wildcard import. It also refuses a new name
/// that meets another variable or another public definition.
pub fn plan_workspace_rename_symbol(
    root: &Path,
    def_abs: &Path,
    def_range: &Range<usize>,
    new_name: &str,
) -> Result<Edits> {
    ensure!(
        is_valid_python_identifier(new_name),
        "invalid Python identifier `{new_name}`"
    );
    let workspace_root =
        project_root(root, &[def_abs.to_path_buf()]).unwrap_or_else(|_| root.to_path_buf());
    let workspace_root = canonical(&workspace_root);
    let def_file = canonical(def_abs);
    let sources = rename_files(&workspace_root)?
        .into_iter()
        .map(|file| {
            let text = fs::read_to_string(&file)
                .with_context(|| format!("cannot read {}", file.display()))?;
            Ok((file, ParsedPythonFile::parse(text)))
        })
        .collect::<Result<Sources>>()?;
    let module = sources
        .get(&def_file)
        .with_context(|| format!("missing defining module {}", def_file.display()))?
        .root();
    let definition = definition_at(module, def_range)
        .filter(|definition| top(*definition))
        .context(
            "workspace rename requires an undecorated top-level function or class definition",
        )?;
    let name = definition
        .field(SynField::Name)
        .context("missing definition name")?;
    let old_name = name.text();
    ensure!(
        new_name != old_name,
        "new_name `{new_name}` must differ from `{old_name}`"
    );
    ensure!(
        !imports_hamilton(module),
        "refusing to rename symbol in Hamilton module {}",
        def_file.display()
    );
    ensure!(
        !reflective(module),
        "refusing to rename `{old_name}` in module with dynamic/reflection calls"
    );
    ensure!(
        !takes_from_itself(&def_file, &sources, old_name),
        "refusing to rename `{old_name}`: {} imports it from itself",
        def_file.display()
    );
    ensure_not_named_outside(&workspace_root, &def_file, &sources, old_name)?;
    ensure_new_name_is_free(&workspace_root, &def_file, &sources, new_name)?;
    let shown = relative_display(&workspace_root, &def_file);
    ensure!(
        count_top_level_bindings(module, old_name) == 1,
        "`{old_name}` is bound multiple times at module level in {shown}"
    );
    let dotted = module_name(&def_file, &sources);
    if let Some((other, _)) = sources.iter().find(|(file, parsed)| {
        **file != def_file && has_qualified_string_ref(parsed.root(), dotted.as_deref(), old_name)
    }) {
        bail!(
            "refusing to rename `{old_name}`: qualified string reference found in {}",
            relative_display(&workspace_root, other)
        );
    }

    let mut def_edits = vec![edit(name, new_name)];
    def_edits.extend(rename_exports(module, old_name, new_name)?);
    def_edits.extend(rename_reads(module, old_name, new_name, &name.range())?);
    let mut edits = Edits::from([(def_file.clone(), def_edits)]);
    rename_importers(&sources, def_file, old_name, new_name, &mut edits)?;
    Ok(edits)
}

/// Whether the module `file` imports itself and can take `name` from there.
fn takes_from_itself(file: &Path, sources: &Sources, name: &str) -> bool {
    let parsed = &sources[file];
    let root = parsed.root();
    let takes_name = |statement: PyNode<'_>| {
        statement
            .field_children(SynField::Name)
            .any(|item| item.field(SynField::Name).unwrap_or(item).text() == name)
    };
    from_statements(root).any(|statement| {
        takes_name(statement) && from_target(file, statement, sources).as_deref() == Some(file)
    }) || identifiers(root, name).any(|node| node.is_field(SynField::Attribute))
        && imports_of(file, parsed, sources)
            .iter()
            .any(|import| import.target == file && import.name.is_none())
}

fn ensure_new_name_is_free(
    workspace_root: &Path,
    def_file: &Path,
    sources: &Sources,
    new_name: &str,
) -> Result<()> {
    let taken = sources
        .iter()
        .filter(|(file, _)| *file != def_file && is_production_path(workspace_root, file))
        .find(|(_, parsed)| {
            parsed.source().contains(new_name)
                && public_top_level_definitions(parsed.root())
                    .iter()
                    .any(|(name, _)| name == new_name)
        });
    if let Some((file, _)) = taken {
        bail!(
            "`{new_name}` already collides with a public definition in {}",
            relative_display(workspace_root, file)
        );
    }
    ensure!(
        !uses_variable(sources[def_file].root(), new_name),
        "`{new_name}` is already bound in {}",
        relative_display(workspace_root, def_file)
    );
    Ok(())
}

/// Renames `old_name` in every file that imports it from `def_file`, and in the files that import
/// it from those.
fn rename_importers(
    sources: &Sources,
    def_file: PathBuf,
    old_name: &str,
    new_name: &str,
    edits: &mut Edits,
) -> Result<()> {
    let index = WorkspaceIndex::build(sources);
    let mut visited = BTreeSet::from([def_file.clone()]);
    let mut queue = VecDeque::from([def_file]);
    while let Some(module) = queue.pop_front() {
        for file in index.importers(&module).filter(|file| **file != module) {
            let caller = Caller {
                sources,
                file,
                parsed: &sources[file],
                module: &module,
                old: old_name,
                new: new_name,
            };
            let (caller_edits, passes_on) = caller.plan()?;
            if !caller_edits.is_empty() {
                edits.entry(file.clone()).or_default().extend(caller_edits);
            }
            if passes_on && visited.insert(file.clone()) {
                queue.push_back(file.clone());
            }
        }
    }
    Ok(())
}

/// Refuses the rename of a name that package metadata, a notebook, a stub, documentation that
/// shows code, or a configuration file uses.
fn ensure_not_named_outside(
    workspace_root: &Path,
    def_file: &Path,
    sources: &Sources,
    old_name: &str,
) -> Result<()> {
    let shown: Vec<String> = sources
        .keys()
        .map(|file| relative_display(workspace_root, file))
        .collect();
    let mut entry_points = EntryPoints::registered_for(shown.iter().map(String::as_str), |file| {
        fs::read_to_string(workspace_root.join(file)).ok()
    });
    let dotted = module_name(def_file, sources);
    let uses: Vec<String> = dotted.as_deref().map_or_else(Vec::new, |module| {
        let stem = module.rsplit('.').next().unwrap_or(module);
        vec![
            format!("{stem}.{old_name}"),
            format!("{stem}:{old_name}"),
            format!("from {module} import"),
            format!("import {module}"),
        ]
    });
    for path in files_under(workspace_root, &[PathBuf::from(".")], |path| {
        names_code_from_outside(path) || is_python_or_stub(path)
    })? {
        let file = workspace_root.join(path);
        if sources.contains_key(&file) {
            continue;
        }
        let text = fs::read_to_string(&file)
            .with_context(|| format!("cannot inspect {}", file.display()))?;
        let is_code = is_python_or_stub(&file) || is_notebook(&file);
        if is_code || uses.iter().any(|written| text.contains(written)) {
            entry_points.name_outside(&text);
        }
    }
    let is_registered = dotted
        .as_deref()
        .is_some_and(|module| entry_points.is_callable(module, old_name));
    ensure!(
        !is_registered && !entry_points.is_named_outside(old_name),
        "refusing to rename registered entry-point or externally named symbol `{old_name}`"
    );
    Ok(())
}

/// Whether a string of the module `root` is `module.symbol` or `module:symbol`.
fn has_qualified_string_ref(root: PyNode<'_>, module: Option<&str>, symbol: &str) -> bool {
    let Some(module) = module.filter(|_| root.source().contains(symbol)) else {
        return false;
    };
    root.dfs().filter_map(python_string_literal).any(|text| {
        text.strip_prefix(module)
            .and_then(|rest| rest.strip_prefix(['.', ':']))
            == Some(symbol)
    })
}

/// How many statements of the module `root` itself bind `name`. Bindings in nested blocks are left
/// out.
fn count_top_level_bindings(root: PyNode<'_>, name: &str) -> usize {
    let binds_name = |statement: PyNode<'_>| {
        definition_in(statement)
            .and_then(|definition| definition.field(SynField::Name))
            .is_some_and(|defined| defined.text() == name)
            || statement.kind() == SynKind::ExpressionStatement
                && statement
                    .named_children()
                    .next()
                    .filter(|value| value.kind() == SynKind::Assignment)
                    .and_then(|assignment| assignment.field(SynField::Left))
                    .is_some_and(|target| {
                        target
                            .dfs()
                            .any(|node| is_name(node, name) && is_bound(node))
                    })
    };
    let imports = |statement: PyNode<'_>| {
        let is_import = matches!(
            statement.kind(),
            SynKind::ImportStatement | SynKind::ImportFromStatement
        );
        statement
            .field_children(SynField::Name)
            .filter(|item| is_import && bound_name(*item) == Some(name))
            .count()
    };
    root.children()
        .map(|statement| usize::from(binds_name(statement)) + imports(statement))
        .sum()
}

/// The variable that the item of an import statement binds.
fn bound_name(item: PyNode<'_>) -> Option<&str> {
    let bound = item.field(SynField::Alias).unwrap_or(item);
    bound.text().split('.').next().map(str::trim)
}

/// Whether the string `node` is a docstring.
fn is_documentation(node: PyNode<'_>) -> bool {
    node.parent().is_some_and(is_docstring)
}

/// Renames `old` in the static `__all__` of the module `root`. Refuses when `__all__` is dynamic,
/// or when another string is exactly `old`.
fn rename_exports(root: PyNode<'_>, old: &str, new: &str) -> Result<Vec<ByteEdit>> {
    let exports = if identifiers(root, "__all__").next().is_some() {
        literal_exports(root).context("cannot update dynamic `__all__`")?
    } else {
        Vec::new()
    };
    let mut edits = Vec::new();
    for node in root.dfs().filter(|node| is_text(*node, old)) {
        if exports.contains(&node) {
            let renamed = replace_string_content(node, new);
            edits.push(renamed.context("cannot locate `__all__` string content")?);
        } else {
            ensure!(
                is_documentation(node),
                "string literal `{old}` outside static `__all__` blocks safe rename"
            );
        }
    }
    Ok(edits)
}

/// Renames every read of the module-level `old` in the module `root`, which is bound at
/// `binding`. Reads of a local `old` stay.
fn rename_reads(
    root: PyNode<'_>,
    old: &str,
    new: &str,
    binding: &Range<usize>,
) -> Result<Vec<ByteEdit>> {
    ensure!(
        !identifiers(root, old).any(is_scope_declaration),
        "`{old}` is declared global/nonlocal and cannot be renamed safely"
    );
    let mut edits = Vec::new();
    for node in identifiers(root, old) {
        if binding.contains(&node.range().start) || label(node) || imported_name(node) {
            continue;
        }
        match resolve_use(&enclosing_scopes(node, None), old, new) {
            Use::Shadowed => {}
            Use::AmbiguousClass => bail!("class body may read `{old}` before binding it"),
            Use::Captured => {
                bail!("renaming `{old}` to `{new}` would be captured by a local `{new}` binding")
            }
            Use::Renamed => {
                ensure!(
                    !is_bound(node),
                    "`{old}` is rebound outside its declaration"
                );
                edits.push(edit(node, new));
            }
        }
    }
    Ok(edits)
}

/// A file that imports the module of a renamed symbol, or the symbol from it.
struct Caller<'a> {
    sources: &'a Sources,
    file: &'a Path,
    parsed: &'a ParsedPythonFile,
    module: &'a Path,
    old: &'a str,
    new: &'a str,
}

impl Caller<'_> {
    /// The edits of the file, and whether others can import the symbol from it.
    fn plan(&self) -> Result<(Vec<ByteEdit>, bool)> {
        let root = self.parsed.root();
        let (old, new) = (self.old, self.new);
        let mut edits = Vec::new();
        let mut unaliased = None;
        for statement in from_statements(root) {
            if from_target(self.file, statement, self.sources).as_deref() != Some(self.module) {
                continue;
            }
            ensure!(
                !is_wildcard(statement),
                "unresolved wildcard import from {} in {}",
                self.module.display(),
                self.file.display()
            );
            for item in statement.field_children(SynField::Name) {
                let name = item.field(SynField::Name).unwrap_or(item);
                if name.text() != old {
                    continue;
                }
                ensure!(
                    top(statement),
                    "non-top-level import of `{old}` in {}",
                    self.file.display()
                );
                ensure!(
                    !reflective(root),
                    "dynamic/reflection call in caller {}",
                    self.file.display()
                );
                edits.push(edit(name, new));
                if item.field(SynField::Alias).is_none() {
                    unaliased = Some(item.range());
                }
            }
        }
        if let Some(binding) = &unaliased {
            ensure!(
                !uses_variable(root, new),
                "`{new}` is already bound in caller {}",
                self.file.display()
            );
            ensure!(
                count_top_level_bindings(root, old) == 1,
                "`{old}` is bound multiple times in caller {}",
                self.file.display()
            );
            edits.extend(rename_reads(root, old, new, binding)?);
            edits.extend(rename_exports(root, old, new)?);
        }
        edits.extend(self.rename_members()?);
        Ok((edits, unaliased.is_some()))
    }

    /// Renames `module.old` for each name under which the file imports the module.
    fn rename_members(&self) -> Result<Vec<ByteEdit>> {
        let root = self.parsed.root();
        let old = self.old;
        let file = self.file.display();
        let mut edits = Vec::new();
        for import in imports_of(self.file, self.parsed, self.sources) {
            if import.target != self.module || import.name.is_some() {
                continue;
            }
            let bound = import.bound.as_str();
            ensure!(
                import.scope == ImportScope::TopLevel,
                "deferred module import in {file}"
            );
            ensure!(
                !reflective(root),
                "dynamic/reflection call in module-importing caller {file}"
            );
            let head = bound.split('.').next().unwrap_or(bound);
            ensure!(
                is_only_imported(root, head),
                "imported module name `{head}` is rebound in {file}"
            );
            ensure!(
                !escapes(root, bound),
                "imported module `{bound}` escapes as a value in {file}"
            );
            ensure!(
                !root
                    .dfs()
                    .any(|node| is_text(node, old) && !is_documentation(node)),
                "string reference `{old}` in module-importing caller {file}"
            );
            for member in identifiers(root, old) {
                let Some(attribute) = member
                    .parent()
                    .filter(|_| member.is_field(SynField::Attribute))
                else {
                    continue;
                };
                let is_of_module = attribute
                    .field(SynField::Object)
                    .is_some_and(|object| object.text() == bound);
                if is_of_module {
                    ensure!(!is_mutated(attribute), "mutating `{bound}.{old}` in {file}");
                    edits.push(edit(member, self.new));
                }
            }
        }
        Ok(edits)
    }
}

/// Whether top-level imports are all that binds `name` in the module `root`, and no pattern reads
/// it.
fn is_only_imported(root: PyNode<'_>, name: &str) -> bool {
    let mut is_imported = false;
    for node in identifiers(root, name) {
        if let Some(statement) = import_around(node) {
            if !top(statement) {
                return false;
            }
            is_imported = true;
        } else if !label(node) && (binds(node) || is_pattern_read(node)) {
            return false;
        }
    }
    is_imported
}

/// Whether the module `root` uses the imported module `bound` as a value, such as an argument, and
/// not only for its members.
fn escapes(root: PyNode<'_>, bound: &str) -> bool {
    let kind = if bound.contains('.') {
        SynKind::Attribute
    } else {
        SynKind::Identifier
    };
    root.dfs()
        .filter(|node| node.kind() == kind && node.text() == bound)
        .any(|node| !label(node) && !imported_name(node) && !node.is_field(SynField::Object))
}
