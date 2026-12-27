//! The modules of a project that a Python file loads: the `__init__.py` of each package it is
//! in, the modules of the project it imports, and what those load in turn.
//!
//! A statement in one of them can change what the file's own code does, as
//! `pio.templates.default = "simple_white"` in a package's `__init__.py` changes every figure
//! of the package. A rule that reports what a file leaves unset reads these modules first.

use std::collections::{HashSet, VecDeque};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

#[cfg(test)]
use serde::{Deserialize, Serialize};

use crate::syntax::{self, Node, Root};

/// The file that makes a folder a package.
const INIT: &str = "__init__.py";

pub(crate) const SOURCE_DIRS: [&str; 2] = ["src", "python"];

/// Whether `found` holds for a module that the file at `path` loads. `root` is the parsed file,
/// which may be newer than the one on disk. The nearest modules are read first.
pub(crate) fn any_loaded(path: &Path, root: &Root, found: impl Fn(&Root) -> bool) -> bool {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut open = VecDeque::from(loaded_by(&path, root));
    let mut seen = HashSet::from([path]);
    while let Some(module) = open.pop_front() {
        if !seen.insert(module.clone()) {
            continue;
        }
        let Ok(text) = fs::read_to_string(&module) else {
            continue;
        };
        let tree = syntax::parse(&text);
        if found(&tree) {
            return true;
        }
        open.extend(loaded_by(&module, &tree));
    }
    false
}

/// The folder that the absolute imports of a module in `package` start from: the folder that
/// holds the outermost package. A file in no package is a script, and Python starts from the
/// script's own folder.
fn import_root(package: &Path, is_file: impl Fn(&Path) -> bool) -> &Path {
    let mut top = package;
    while is_file(&top.join(INIT)) {
        let Some(above) = top.parent() else {
            break;
        };
        top = above;
    }
    top
}

/// The folder and the dotted name that the `from` import `import` starts from. `None` for a
/// relative import that climbs above the file system.
fn from_module<'p>(
    import: &Node<'_>,
    package: &'p Path,
    top: &'p Path,
) -> Option<(&'p Path, Vec<String>)> {
    let module = import.field("module_name")?;
    if module.kind() != "relative_import" {
        return Some((top, parts(&module)));
    }
    let dots = module.child(0).map_or(1, |prefix| prefix.text().len());
    let base = package.ancestors().nth(dots.saturating_sub(1))?;
    let named = module
        .children()
        .find(|child| child.kind() == "dotted_name");
    Some((base, named.as_ref().map_or_default(parts)))
}

/// The files that the module at `path` loads itself: the `__init__.py` of each package it is in,
/// and each module it imports unconditionally at module level that is in the same project.
fn loaded_by(path: &Path, root: &Root) -> Vec<PathBuf> {
    let package = path.parent().unwrap_or(Path::new(""));
    let top = import_root(package, is_disk_file_exact);
    let mut loaded: Vec<PathBuf> = (package.ancestors())
        .take_while(|folder| *folder != top)
        .map(|folder| folder.join(INIT))
        .collect();
    for import in root.root().children() {
        match &*import.kind() {
            "import_statement" => {
                for name in import.field_children("name") {
                    loaded.extend(module_files(top, &parts(&name)));
                }
            }
            "import_from_statement" => {
                let Some((base, mut module)) = from_module(&import, package, top) else {
                    continue;
                };
                loaded.extend(module_files(base, &module));
                for name in import.field_children("name") {
                    module.extend(parts(&name));
                    loaded.extend(module_files(base, &module));
                    module.pop();
                }
            }
            _ => {}
        }
    }
    loaded
}

#[cfg(test)]
/// Where an import statement sits in a module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) enum ImportScope {
    /// Executed when the module itself is imported.
    TopLevel,
    /// Executed only when a function or lambda runs.
    Deferred,
    /// Guarded by an `if TYPE_CHECKING:` branch.
    TypeChecking,
}

#[cfg(test)]
/// One name that a module of the project gives to the file that imports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Import {
    /// The file of the imported module.
    pub(crate) module: PathBuf,
    /// The name that `from module import name` takes from it. `None` when the module itself is
    /// imported.
    pub(crate) name: Option<String>,
    /// The name the importing file uses for the module or the name.
    pub(crate) bound: String,
    /// The line of the import statement, counted from 1.
    pub(crate) line: usize,
    /// Whether the import runs at module load time, inside a function, or only for type checking.
    pub(crate) scope: ImportScope,
}

/// The dotted Python module name of `path` relative to its outermost package root.
pub(crate) fn module_name(path: &Path, is_file: impl Fn(&Path) -> bool) -> Option<String> {
    let package = path.parent().unwrap_or(Path::new(""));
    let top = import_root(package, is_file);
    relative_module_name(path.strip_prefix(top).ok()?)
}

/// The dotted name of a Python file relative to its import root.
pub(crate) fn relative_module_name(relative: &Path) -> Option<String> {
    let mut parts: Vec<String> = relative
        .components()
        .filter_map(|part| part.as_os_str().to_str().map(str::to_owned))
        .collect();
    let last = parts.pop()?;
    if last == INIT {
        if parts.is_empty() {
            return None;
        }
    } else {
        let stem = Path::new(&last).file_stem()?.to_str()?.to_owned();
        parts.push(stem);
    }
    Some(parts.join("."))
}

#[cfg(test)]
/// Whether `node` references `TYPE_CHECKING`, directly or as an attribute such as
/// `typing.TYPE_CHECKING`.
fn mentions_type_checking(node: &Node<'_>) -> bool {
    node.dfs().any(|item| match item.kind().as_ref() {
        "identifier" => item.text() == "TYPE_CHECKING",
        "attribute" => item
            .field("attribute")
            .is_some_and(|attr| attr.text() == "TYPE_CHECKING"),
        _ => false,
    })
}

#[cfg(test)]
/// Evaluates `expr` at runtime assuming `TYPE_CHECKING` is `False`, returning `None` when the
/// truth value cannot be determined statically.
fn eval_runtime_truth(node: &Node<'_>) -> Option<bool> {
    match node.kind().as_ref() {
        "parenthesized_expression" => node
            .named_children()
            .find(|child| !child.kind().contains("comment"))
            .and_then(|inner| eval_runtime_truth(&inner)),
        "true" => Some(true),
        "false" => Some(false),
        "identifier" => (node.text() == "TYPE_CHECKING").then_some(false),
        "attribute" => node
            .field("attribute")
            .is_some_and(|attr| attr.text() == "TYPE_CHECKING")
            .then_some(false),
        "not_operator" => node
            .field("argument")
            .and_then(|arg| eval_runtime_truth(&arg))
            .map(|value| !value),
        "boolean_operator" => {
            let op = node.field("operator")?.text();
            let left = node.field("left").and_then(|n| eval_runtime_truth(&n));
            let right = node.field("right").and_then(|n| eval_runtime_truth(&n));
            match op.as_ref() {
                "and" => match (left, right) {
                    (Some(false), _) | (_, Some(false)) => Some(false),
                    (Some(true), Some(true)) => Some(true),
                    _ => None,
                },
                "or" => match (left, right) {
                    (Some(true), _) | (_, Some(true)) => Some(true),
                    (Some(false), Some(false)) => Some(false),
                    _ => None,
                },
                _ => None,
            }
        }
        "comparison_operator" => {
            let operands: Vec<Node<'_>> = node
                .named_children()
                .filter(|child| !child.kind().contains("comment"))
                .collect();
            let ops: Vec<String> = node
                .children()
                .filter(|child| !child.is_named())
                .map(|child| child.text().into_owned())
                .collect();
            if operands.len() != 2 || ops.is_empty() {
                return None;
            }
            let op = ops.join(" ");
            let op = op.split_whitespace().collect::<Vec<_>>().join(" ");
            let left = eval_runtime_truth(&operands[0])?;
            let right = eval_runtime_truth(&operands[1])?;
            match op.as_str() {
                "==" | "is" => Some(left == right),
                "!=" | "is not" => Some(left != right),
                _ => None,
            }
        }
        _ => None,
    }
}

#[cfg(test)]
/// Evaluates an `if_statement` or `elif_clause` condition that mentions `TYPE_CHECKING` at
/// runtime: `Some(false)` means the consequence runs only during type checking, while
/// `Some(true)` means the consequence runs at runtime and any alternative branch runs only during
/// type checking.
fn type_checking_runtime_truth(branch: &Node<'_>) -> Option<bool> {
    let condition = branch.field("condition")?;
    if !mentions_type_checking(&condition) {
        return None;
    }
    eval_runtime_truth(&condition)
}

#[cfg(test)]
/// Where `import` sits in the module AST.
fn import_scope(import: &Node<'_>) -> ImportScope {
    let mut deferred = false;
    let mut child_id = import.node_id();
    let mut child_kind = import.kind().into_owned();
    for ancestor in import.ancestors() {
        let kind = ancestor.kind();
        match kind.as_ref() {
            "if_statement" => {
                if let Some(runtime_truth) = type_checking_runtime_truth(&ancestor) {
                    let in_consequence = ancestor
                        .field("consequence")
                        .is_some_and(|consequence| consequence.node_id() == child_id);
                    if !runtime_truth && in_consequence {
                        return ImportScope::TypeChecking;
                    }
                    if runtime_truth && matches!(child_kind.as_str(), "else_clause" | "elif_clause")
                    {
                        return ImportScope::TypeChecking;
                    }
                }
            }
            "elif_clause" => {
                if type_checking_runtime_truth(&ancestor) == Some(false)
                    && ancestor
                        .field("consequence")
                        .is_some_and(|consequence| consequence.node_id() == child_id)
                {
                    return ImportScope::TypeChecking;
                }
            }
            "function_definition" | "lambda" => {
                deferred = true;
            }
            _ => {}
        }
        child_id = ancestor.node_id();
        child_kind = kind.into_owned();
    }
    if deferred {
        ImportScope::Deferred
    } else {
        ImportScope::TopLevel
    }
}

/// Resolves an absolute dotted module path starting from `top`, falling back to enclosing
/// directories (and `src/` or `python/` roots below them) so PEP 420 namespace packages and
/// tests importing sibling source roots resolve without an unbroken chain of `__init__.py`.
fn resolve_absolute_module(
    package: &Path,
    top: &Path,
    parts: &[String],
    is_file: &impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    if let Some(found) = module_file(top, parts, is_file) {
        return Some(found);
    }
    for ancestor in package.ancestors() {
        if ancestor != top
            && let Some(found) = module_file(ancestor, parts, is_file)
        {
            return Some(found);
        }
        for sub in SOURCE_DIRS {
            let root = ancestor.join(sub);
            if root != top
                && let Some(found) = module_file(&root, parts, is_file)
            {
                return Some(found);
            }
        }
    }
    None
}

pub(crate) fn resolve_from_module(
    path: &Path,
    import: &Node<'_>,
    is_file: &impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let package = path.parent()?;
    let top = import_root(package, is_file);
    let (base, module) = from_module(import, package, top)?;
    if import.field("module_name")?.kind() == "relative_import" {
        if module.is_empty() {
            return Some(base.join(INIT)).filter(|init| is_file(init));
        }
        module_file(base, &module, is_file)
    } else {
        resolve_absolute_module(package, top, &module, is_file)
    }
}

#[cfg(test)]
/// Every import of a module of the same project in the file at `path`, resolving module
/// existence with `is_file` so callers can pass an in-memory file set instead of reading disk.
pub(crate) fn imported_with(
    path: &Path,
    root: &Root,
    is_file: impl Fn(&Path) -> bool,
) -> Vec<Import> {
    let package = path.parent().unwrap_or(Path::new(""));
    let top = import_root(package, &is_file);
    let mut imports = Vec::new();
    for import in root.root().dfs() {
        let line = import.start_pos().line() + 1;
        match &*import.kind() {
            "import_statement" => {
                let scope = import_scope(&import);
                for name in import.field_children("name") {
                    let dotted = parts(&name);
                    let Some(module) = resolve_absolute_module(package, top, &dotted, &is_file)
                    else {
                        continue;
                    };
                    imports.push(Import {
                        module,
                        name: None,
                        bound: bound_name(&name).unwrap_or_else(|| dotted.join(".")),
                        line,
                        scope,
                    });
                }
            }
            "import_from_statement" => {
                let scope = import_scope(&import);
                let Some((base, mut module)) = from_module(&import, package, top) else {
                    continue;
                };
                let Some(package_file) = resolve_from_module(path, &import, &is_file) else {
                    continue;
                };
                let resolved_base =
                    base_for_module(&package_file, &module).unwrap_or_else(|| base.to_path_buf());
                for name in import.field_children("name") {
                    let taken = parts(&name);
                    module.extend(taken.iter().cloned());
                    let found = module_file(&resolved_base, &module, &is_file);
                    module.truncate(module.len() - taken.len());
                    let bound = bound_name(&name).unwrap_or_else(|| taken.join("."));
                    imports.push(match found {
                        Some(submodule) => Import {
                            module: submodule,
                            name: None,
                            bound,
                            line,
                            scope,
                        },
                        None => Import {
                            module: package_file.clone(),
                            name: Some(taken.join(".")),
                            bound,
                            line,
                            scope,
                        },
                    });
                }
            }
            _ => {}
        }
    }
    imports
}

#[cfg(test)]
/// Recovers the root directory from which `resolved` was found for `parts`.
fn base_for_module(resolved: &Path, parts: &[String]) -> Option<PathBuf> {
    let mut dir = resolved.parent()?;
    let depth = if resolved.file_name().is_some_and(|name| name == INIT) {
        parts.len()
    } else {
        parts.len().saturating_sub(1)
    };
    for _ in 0..depth {
        dir = dir.parent()?;
    }
    Some(dir.to_path_buf())
}

/// The file of the module `parts` below the folder `base`: the `__init__.py` of a package, or
/// the file of a module. `None` for a module that is not below `base`.
fn module_file(base: &Path, parts: &[String], is_file: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let (last, packages) = parts.split_last()?;
    let folder = packages
        .iter()
        .fold(base.to_path_buf(), |at, part| at.join(part));
    [
        folder.join(last).join(INIT),
        folder.join(format!("{last}.py")),
    ]
    .into_iter()
    .find(|file| is_file(file))
}

#[cfg(test)]
/// The name after `as` in `a.b as c`.
fn bound_name(name: &Node<'_>) -> Option<String> {
    (name.kind() == "aliased_import")
        .then(|| name.field("alias"))
        .flatten()
        .map(|alias| alias.text().into_owned())
}

/// The parts of a dotted module name. For `a.b as c` they are the parts of `a.b`.
fn parts(name: &Node<'_>) -> Vec<String> {
    let dotted = match name.field("name") {
        Some(dotted) if name.kind() == "aliased_import" => dotted,
        _ => name.clone(),
    };
    dotted
        .text()
        .split('.')
        .map(|part| part.trim().to_owned())
        .collect()
}

/// Whether `dir` contains an entry whose exact on-disk name is `name`.
fn dir_has_exact_name(dir: &Path, name: &OsStr) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return true;
    };
    entries.flatten().any(|entry| entry.file_name() == name)
}

/// Parent directory of `path`, using `.` when `path` has no directory prefix.
fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

/// Checks that `path`'s file name (and parent package folder for `__init__.py`) matches exact
/// directory entries reported by `dir_contains`.
pub(crate) fn exact_leaf_entry(
    path: &Path,
    mut dir_contains: impl FnMut(&Path, &OsStr) -> bool,
) -> bool {
    let Some(file_name) = path.file_name() else {
        return true;
    };
    let parent = parent_dir(path);
    if !dir_contains(parent, file_name) {
        return false;
    }
    if file_name == OsStr::new(INIT)
        && let Some(pkg_name) = parent.file_name()
    {
        return dir_contains(parent_dir(parent), pkg_name);
    }
    true
}

/// Whether `path` is a regular file on disk whose file name (and parent package folder for
/// `__init__.py`) matches the exact on-disk entry case.
pub(crate) fn is_disk_file_exact(path: &Path) -> bool {
    path.is_file() && exact_leaf_entry(path, dir_has_exact_name)
}

/// The files that importing the module `parts` from the folder `base` runs: the `__init__.py`
/// of each package on the way, and the module itself. Empty for a module that is not below
/// `base`, such as one of the standard library.
fn module_files(base: &Path, parts: &[String]) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut folder = base.to_path_buf();
    for (nth, part) in parts.iter().enumerate() {
        let file_name = format!("{part}.py");
        let file = folder.join(&file_name);
        let sub = folder.join(part);
        let init = sub.join(INIT);
        if init.is_file()
            && dir_has_exact_name(&folder, OsStr::new(part))
            && dir_has_exact_name(&sub, OsStr::new(INIT))
        {
            files.push(init);
            folder = sub;
        } else if nth + 1 == parts.len()
            && file.is_file()
            && dir_has_exact_name(&folder, OsStr::new(&file_name))
        {
            files.push(file);
            break;
        } else if sub.is_dir() && dir_has_exact_name(&folder, OsStr::new(part)) {
            folder = sub;
        } else {
            break;
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use tempfile::TempDir;

    use super::{ImportScope, imported_with, is_disk_file_exact};
    use crate::repo_tree::Tree;
    use crate::repo_tree::gix_source::Listing;
    use crate::syntax;

    fn scopes_for(source: &str) -> Vec<(String, ImportScope)> {
        let root = syntax::parse(source);
        let path = Path::new("/proj/a.py");
        let files = [Path::new("/proj/a.py"), Path::new("/proj/b.py")];
        imported_with(path, &root, |candidate| files.contains(&candidate))
            .into_iter()
            .map(|imp| (imp.bound, imp.scope))
            .collect()
    }

    #[test]
    fn type_checking_positive_and_negative_controls() {
        let cases: &[(&str, &str, ImportScope)] = &[
            (
                "positive bare TYPE_CHECKING",
                "from typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    from b import y\n",
                ImportScope::TypeChecking,
            ),
            (
                "positive qualified typing.TYPE_CHECKING",
                "import typing\nif typing.TYPE_CHECKING:\n    from b import y\n",
                ImportScope::TypeChecking,
            ),
            (
                "positive conjunction with TYPE_CHECKING",
                "from typing import TYPE_CHECKING\nif TYPE_CHECKING and flag:\n    from b import y\n",
                ImportScope::TypeChecking,
            ),
            (
                "positive TYPE_CHECKING is True",
                "from typing import TYPE_CHECKING\nif TYPE_CHECKING is True:\n    from b import y\n",
                ImportScope::TypeChecking,
            ),
            (
                "positive elif TYPE_CHECKING",
                "from typing import TYPE_CHECKING\nif flag:\n    pass\nelif TYPE_CHECKING:\n    from b import y\n",
                ImportScope::TypeChecking,
            ),
            (
                "positive else branch of if not TYPE_CHECKING",
                "from typing import TYPE_CHECKING\nif not TYPE_CHECKING:\n    pass\nelse:\n    from b import y\n",
                ImportScope::TypeChecking,
            ),
            (
                "negative if not TYPE_CHECKING runs at runtime",
                "from typing import TYPE_CHECKING\nif not TYPE_CHECKING:\n    from b import y\n",
                ImportScope::TopLevel,
            ),
            (
                "negative if not typing.TYPE_CHECKING runs at runtime",
                "import typing\nif not typing.TYPE_CHECKING:\n    from b import y\n",
                ImportScope::TopLevel,
            ),
            (
                "negative else branch of if TYPE_CHECKING runs at runtime",
                "from typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    pass\nelse:\n    from b import y\n",
                ImportScope::TopLevel,
            ),
            (
                "negative disjunction TYPE_CHECKING or flag may run at runtime",
                "from typing import TYPE_CHECKING\nif TYPE_CHECKING or flag:\n    from b import y\n",
                ImportScope::TopLevel,
            ),
            (
                "negative TYPE_CHECKING is False runs at runtime",
                "from typing import TYPE_CHECKING\nif TYPE_CHECKING is False:\n    from b import y\n",
                ImportScope::TopLevel,
            ),
            (
                "negative not TYPE_CHECKING and flag may run at runtime",
                "from typing import TYPE_CHECKING\nif not TYPE_CHECKING and flag:\n    from b import y\n",
                ImportScope::TopLevel,
            ),
            (
                "negative plain if False without TYPE_CHECKING stays top-level",
                "if False:\n    from b import y\n",
                ImportScope::TopLevel,
            ),
        ];

        for &(label, source, expected) in cases {
            assert_eq!(
                scopes_for(source),
                vec![("y".to_owned(), expected)],
                "{label}"
            );
        }
    }

    #[test]
    fn case_mismatched_symbol_resolves_to_package_init_not_lowercase_module() {
        let dir = TempDir::new().expect("create temp dir");
        let files = [
            ("pkg/__init__.py", ""),
            ("pkg/delta/__init__.py", "from pkg.delta.d import D\n"),
            (
                "pkg/delta/d.py",
                "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from pkg.epsilon import E\n",
            ),
            ("pkg/epsilon/__init__.py", "from pkg.epsilon.e import E\n"),
            ("pkg/epsilon/e.py", "from pkg.delta import D\n"),
            (
                "pkg/util.py",
                "def make_z() -> object:\n    from pkg.zeta import Z\n    return Z\n",
            ),
            ("pkg/zeta/__init__.py", "from pkg.zeta.z import Z\n"),
            ("pkg/zeta/z.py", "from pkg.util import make_z\n"),
        ];
        for (rel, content) in files {
            let path = dir.path().join(rel);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("create parent dirs");
            }
            fs::write(path, content).expect("write fixture file");
        }
        let root = fs::canonicalize(dir.path()).expect("canonicalize tempdir");
        let listing = Listing::of(
            std::slice::from_ref(&root),
            Tree {
                top: Some(&root),
                shown_from: None,
            },
            Some(&root),
        );

        assert!(!listing.exists(&root.join("pkg/epsilon/E.py")));
        assert!(listing.exists(&root.join("pkg/epsilon/e.py")));
        assert!(!listing.exists(&root.join("pkg/Epsilon/__init__.py")));
        assert!(!is_disk_file_exact(&root.join("pkg/epsilon/E.py")));
        assert!(is_disk_file_exact(&root.join("pkg/epsilon/e.py")));

        let delta_path = root.join("pkg/delta/d.py");
        let delta_src = fs::read_to_string(&delta_path).expect("read delta/d.py");
        let delta_imports = imported_with(&delta_path, &syntax::parse(&delta_src), |candidate| {
            listing.exists(candidate)
        });
        assert_eq!(delta_imports.len(), 1);
        assert_eq!(
            delta_imports[0].module,
            root.join("pkg/epsilon/__init__.py")
        );
        assert_eq!(delta_imports[0].name.as_deref(), Some("E"));
        assert_eq!(delta_imports[0].line, 4);
        assert_eq!(delta_imports[0].scope, ImportScope::TypeChecking);

        let util_path = root.join("pkg/util.py");
        let util_src = fs::read_to_string(&util_path).expect("read util.py");
        let util_imports = imported_with(&util_path, &syntax::parse(&util_src), |candidate| {
            listing.exists(candidate)
        });
        assert_eq!(util_imports.len(), 1);
        assert_eq!(util_imports[0].module, root.join("pkg/zeta/__init__.py"));
        assert_eq!(util_imports[0].name.as_deref(), Some("Z"));
        assert_eq!(util_imports[0].line, 2);
        assert_eq!(util_imports[0].scope, ImportScope::Deferred);
    }
}
