//! The imports of a parsed file, resolved by `xpd_graph` against the files of a workspace.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use xpd_graph::{ImportEdge, ModuleGraphFacts, from_python_facts};
use xpd_python::module_facts::{ImportScope, PythonModuleFacts, RawImport, extract_module_facts};
use xpd_python::{PyNode, SynField, SynKind, SyntaxView};

use super::python_workspace::{ParsedPythonFile, Sources};

static NO_FACTS: LazyLock<PythonModuleFacts> = LazyLock::new(|| extract_module_facts(""));

fn resolved(file: &Path, imports: Vec<RawImport>, sources: &Sources) -> ModuleGraphFacts {
    let facts = PythonModuleFacts {
        imports,
        ..NO_FACTS.clone()
    };
    from_python_facts(facts, "", None, file, &|path| sources.contains_key(path))
}

/// The dotted name of the module at `file`, from the folder that holds its outermost package.
pub(super) fn module_name(file: &Path, sources: &Sources) -> Option<String> {
    resolved(file, Vec::new(), sources).module_name
}

/// What `file` imports from the workspace. Wildcard imports are left out.
pub(super) fn imports_of(
    file: &Path,
    parsed: &ParsedPythonFile,
    sources: &Sources,
) -> Vec<ImportEdge> {
    resolved(file, parsed.imports().to_vec(), sources).imports
}

/// The file that the `from` import `statement` of `file` takes names from. No module is called
/// `*`, so this never finds a submodule instead.
pub(super) fn from_target(
    file: &Path,
    statement: PyNode<'_>,
    sources: &Sources,
) -> Option<PathBuf> {
    let module = statement.field(SynField::ModuleName)?;
    let is_relative = module.kind() == SynKind::RelativeImport;
    let (level, dotted) = if is_relative {
        let dots = module.child(0)?.children().count();
        let named = module
            .children()
            .find(|child| child.kind() == SynKind::DottedName);
        (u32::try_from(dots).ok()?, named)
    } else {
        (0, Some(module))
    };
    let import = RawImport {
        level,
        module: dotted.map(dotted_text),
        name: Some("*".to_owned()),
        bound: "*".to_owned(),
        is_from: true,
        line: statement.line(),
        scope: ImportScope::TopLevel,
    };
    let edge = resolved(file, vec![import], sources).imports.pop()?;
    Some(edge.target)
}

/// The dotted name `node` without the spaces that Python allows around its dots.
fn dotted_text(node: PyNode<'_>) -> String {
    let parts: Vec<&str> = node.text().split('.').map(str::trim).collect();
    parts.join(".")
}

pub(super) fn is_wildcard(statement: PyNode<'_>) -> bool {
    statement
        .children()
        .any(|child| child.kind() == SynKind::WildcardImport)
}

/// The `from` imports of the module `root` at any depth.
pub(super) fn from_statements(root: PyNode<'_>) -> impl Iterator<Item = PyNode<'_>> {
    root.dfs()
        .filter(|node| node.kind() == SynKind::ImportFromStatement)
}

/// How often Python code imports from a module a name that the same block has imported from it
/// already, in the same statement or in an earlier one.
pub fn repeated_imports(root: PyNode<'_>) -> usize {
    let mut seen = HashSet::new();
    let mut repeats = 0;
    for import in root
        .dfs()
        .filter(|node| node.kind() == SynKind::ImportFromStatement)
    {
        let block = import.parent().map(|parent| parent.range().start);
        let module = import.field(SynField::ModuleName).map(PyNode::text);
        for name in import.field_children(SynField::Name) {
            if !seen.insert((block, module, name.text())) {
                repeats += 1;
            }
        }
    }
    repeats
}

/// [`repeated_imports`] of the Python source `src`.
pub fn repeated_imports_in_source(src: &str) -> usize {
    repeated_imports(SyntaxView::parse(src).root(src))
}
