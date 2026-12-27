//! Python facts for the graph: what `xpd_python` reads from one file, with its imports resolved
//! against the files of the workspace.

use std::path::{Path, PathBuf};

use ruff_db::files::File;
use xpd_python::module_facts::{
    self as python, PythonModuleFacts, RawImport, extract_module_facts,
    extract_notebook_module_facts,
};

use crate::{
    Bindings, DottedAliasFact, ExportSurface, ExtractContext, ForwarderDirection, ForwarderFact,
    GraphLanguage, ImportEdge, ImportScope, LanguageBackend, ModuleEntryPoints, ModuleGraphFacts,
    ModuleReferences, SymbolCall, SymbolDefinition, UnreadInitFact, Zone, classify_file_zone,
};

/// The file that makes a folder a package.
const INIT: &str = "__init__.py";

/// Folders below a project folder that can hold its import root.
const SOURCE_DIRS: [&str; 2] = ["src", "python"];

/// Reads Python modules, stubs and Jupyter notebooks.
#[derive(Debug, Clone, Copy, Default)]
pub struct PythonBackend;

impl LanguageBackend for PythonBackend {
    fn language(&self) -> GraphLanguage {
        GraphLanguage::Python
    }

    fn supports_path(&self, path: &Path) -> bool {
        has_extension(path, &["py", "pyi", "ipynb"])
    }

    /// `None` for a notebook whose JSON cannot be read. A module with a syntax error keeps the
    /// facts that the parser recovers.
    fn extract_facts(&self, ctx: &ExtractContext<'_>) -> Option<ModuleGraphFacts> {
        let facts = if has_extension(ctx.absolute, &["ipynb"]) {
            extract_notebook_module_facts(ctx.text).ok()?
        } else {
            extract_module_facts(ctx.text)
        };
        Some(from_python_facts(
            facts,
            ctx.shown,
            ctx.tracked,
            ctx.absolute,
            ctx.path_exists,
        ))
    }
}

/// The graph facts of `file`, from the facts that `db` keeps for it. Only the resolution of its
/// imports runs again, because `path_exists` is not a query that `db` can track.
pub fn module_graph_facts_from_db<'db>(
    db: &'db dyn xpd_python::Db,
    file: File,
    shown: &str,
    tracked: Option<&str>,
    absolute: &Path,
    path_exists: &dyn Fn(&Path) -> bool,
) -> ModuleGraphFacts {
    let facts = python::module_facts(db, file).clone();
    from_python_facts(facts, shown, tracked, absolute, path_exists)
}

fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|found| {
            extensions
                .iter()
                .any(|extension| found.eq_ignore_ascii_case(extension))
        })
}

/// Resolves cached file facts against the current workspace, including unsaved files.
pub fn from_python_facts(
    facts: PythonModuleFacts,
    shown: &str,
    tracked: Option<&str>,
    absolute: &Path,
    path_exists: &dyn Fn(&Path) -> bool,
) -> ModuleGraphFacts {
    let zone = classify_file_zone(Path::new(shown));
    let resolver = ImportResolver::new(absolute, path_exists);
    let definitions = facts
        .definitions
        .iter()
        .map(|definition| SymbolDefinition {
            name: definition.name.clone(),
            line: definition.line,
            decorated: definition.decorated,
            parameters: definition.parameters.clone(),
            references: definition.references.clone(),
            thin_wrapper_callee: definition.thin_wrapper_callee.clone(),
            route_or_overload_decorated: definition.route_or_overload_decorated,
            body_statements: definition.body_statements,
            is_exported: facts.exports(&definition.name),
        })
        .collect();
    let unread_init_candidates = if zone == Zone::Production {
        facts
            .unread_init_candidates
            .into_iter()
            .map(|candidate| UnreadInitFact {
                class_name: candidate.class_name,
                param: candidate.param,
                attr: candidate.attr,
                line: candidate.line,
            })
            .collect()
    } else {
        Vec::new()
    };
    ModuleGraphFacts {
        language: GraphLanguage::Python,
        shown: shown.to_owned(),
        tracked: tracked.map(str::to_owned),
        file: absolute.to_path_buf(),
        module_name: module_name(absolute, resolver.top),
        zone,
        loc: facts.loc,
        statements: facts.statements,
        doc: facts.doc,
        imports: facts
            .imports
            .iter()
            .filter_map(|import| resolver.edge(import))
            .collect(),
        exports: ExportSurface {
            has_explicit_all: facts.has_dunder_all,
            static_exports: facts.static_all,
            is_facade: facts.is_facade,
        },
        definitions,
        references: ModuleReferences {
            mentions: facts.mentions,
            import_mentions: facts.import_mentions,
            top_level_mentions: facts.top_level_mentions,
            quoted: facts.quoted,
            quoted_modules: facts.quoted_modules,
            function_names: facts.function_names,
            calls: facts
                .calls
                .into_iter()
                .map(|call| SymbolCall {
                    name: call.name,
                    line: call.line,
                    statement_line: call.statement_line,
                })
                .collect(),
            external_attr_reads: facts.external_attr_reads,
            class_self_reads: facts.class_self_reads,
            class_bases: facts.class_bases,
        },
        forwards: facts
            .forwarders
            .into_iter()
            .map(|forwarder| ForwarderFact {
                direction: match forwarder.direction {
                    python::ForwarderDirection::MethodToFunction => {
                        ForwarderDirection::MethodToFunction
                    }
                    python::ForwarderDirection::FunctionToMethod => {
                        ForwarderDirection::FunctionToMethod
                    }
                },
                class_name: forwarder.class_name,
                method: forwarder.method,
                function: forwarder.function,
                line: forwarder.line,
            })
            .collect(),
        entry_points: ModuleEntryPoints {
            has_main_guard: facts.has_main_guard,
            is_root: false,
            is_init: is_init_py(absolute),
            is_entrypoint: false,
        },
        bindings: match facts.bindings {
            python::Bindings::Static => Bindings::Static,
            python::Bindings::Dynamic => Bindings::Dynamic,
        },
        dotted_aliases: facts
            .dotted_aliases
            .into_iter()
            .map(|alias| DottedAliasFact {
                left: alias.left,
                module_binding: alias.module_binding,
                attr: alias.attr,
                line: alias.line,
            })
            .collect(),
        compat_reexport_import_lines: facts.compat_reexport_import_lines,
        unread_init_candidates,
        suppress_orphan: false,
    }
}

fn is_init_py(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == INIT)
}

/// The folder that the absolute imports of a module in `package` start from: the folder that
/// holds the outermost package. A file in no package is a script, and Python starts from the
/// script's own folder.
fn import_root<'p>(package: &'p Path, path_exists: &dyn Fn(&Path) -> bool) -> &'p Path {
    let mut top = package;
    while path_exists(&top.join(INIT)) {
        let Some(above) = top.parent() else {
            break;
        };
        top = above;
    }
    top
}

/// The dotted name of the file at `path` below its import root `top`. `None` for an `__init__.py`
/// that is not in a folder below `top`.
fn module_name(path: &Path, top: &Path) -> Option<String> {
    let mut parts: Vec<&str> = path
        .strip_prefix(top)
        .ok()?
        .iter()
        .filter_map(|part| part.to_str())
        .collect();
    let last = parts.pop()?;
    if last != INIT {
        parts.push(Path::new(last).file_stem()?.to_str()?);
    }
    (!parts.is_empty()).then(|| parts.join("."))
}

/// The file of the module `parts` below the folder `base`: the `__init__.py` of a package, or
/// the file of a module.
fn module_file(
    base: &Path,
    parts: &[&str],
    path_exists: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let (last, packages) = parts.split_last()?;
    let mut folder = base.to_path_buf();
    folder.extend(packages);
    [
        folder.join(last).join(INIT),
        folder.join(format!("{last}.py")),
    ]
    .into_iter()
    .find(|file| path_exists(file))
}

/// The folder that `resolved` was found from for the module `parts`.
fn base_for_module<'p>(resolved: &'p Path, parts: &[&str]) -> Option<&'p Path> {
    let above_file = usize::from(!is_init_py(resolved));
    resolved.ancestors().nth(1 + parts.len() - above_file)
}

/// Resolves the imports of one file to the files of its workspace.
struct ImportResolver<'a> {
    package: &'a Path,
    top: &'a Path,
    path_exists: &'a dyn Fn(&Path) -> bool,
}

impl<'a> ImportResolver<'a> {
    fn new(importer: &'a Path, path_exists: &'a dyn Fn(&Path) -> bool) -> Self {
        let package = importer.parent().unwrap_or(Path::new(""));
        Self {
            package,
            top: import_root(package, path_exists),
            path_exists,
        }
    }

    /// `None` for a module outside the workspace, such as one of the standard library.
    fn edge(&self, import: &RawImport) -> Option<ImportEdge> {
        let module: Vec<&str> = import
            .module
            .as_deref()
            .map_or_else(Vec::new, |module| module.split('.').collect());
        let (target, name) = match import.name.as_deref() {
            Some(name) if import.is_from => self.resolve_from(import.level, &module, name)?,
            _ => (self.absolute_module(&module)?, None),
        };
        Some(ImportEdge {
            target,
            name,
            bound: import.bound.clone(),
            line: import.line,
            scope: match import.scope {
                python::ImportScope::TopLevel => ImportScope::TopLevel,
                python::ImportScope::Deferred => ImportScope::Deferred,
                python::ImportScope::TypeChecking => ImportScope::TypeChecking,
            },
        })
    }

    /// The file that `from module import name` reads, and the name it takes from that file. The
    /// name is `None` when it is a submodule. A namespace package has no file of its own, so only
    /// its submodules resolve.
    fn resolve_from(
        &self,
        level: u32,
        module: &[&str],
        name: &str,
    ) -> Option<(PathBuf, Option<String>)> {
        let submodule: Vec<&str> = module.iter().copied().chain([name]).collect();
        if level == 0 {
            let Some(package_file) = self.absolute_module(module) else {
                return Some((self.absolute_module(&submodule)?, None));
            };
            let base = base_for_module(&package_file, module)?;
            return Some(match module_file(base, &submodule, self.path_exists) {
                Some(file) => (file, None),
                None => (package_file, Some(name.to_owned())),
            });
        }
        let above = usize::try_from(level - 1).ok()?;
        let base = self.package.ancestors().nth(above)?;
        if let Some(file) = module_file(base, &submodule, self.path_exists) {
            return Some((file, None));
        }
        let package_file = if module.is_empty() {
            Some(base.join(INIT)).filter(|init| (self.path_exists)(init))
        } else {
            module_file(base, module, self.path_exists)
        }?;
        Some((package_file, Some(name.to_owned())))
    }

    /// The file of an absolute module below the import root. Without an unbroken chain of
    /// `__init__.py` files the import root can be too low, as in a PEP 420 namespace package or in
    /// tests beside a `src` folder, so the folders above and their source folders come next.
    fn absolute_module(&self, parts: &[&str]) -> Option<PathBuf> {
        let find = |base: &Path| module_file(base, parts, self.path_exists);
        find(self.top).or_else(|| {
            self.package.ancestors().find_map(|folder| {
                find(folder).or_else(|| SOURCE_DIRS.iter().find_map(|sub| find(&folder.join(sub))))
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use ruff_db::files::system_path_to_file;
    use ruff_db::system::{SystemPath, TestSystem};
    use xpd_db::{Environment, OverlaySystem};
    use xpd_python::ProjectDatabase;

    use super::*;
    use crate::{EntryPoints, FindingKind, GraphFinding, analyze_modules};

    const ROOT: &str = "/work";

    fn extract(shown: &str, text: &str, files: &[&str]) -> Option<ModuleGraphFacts> {
        let root = Path::new(ROOT);
        PythonBackend.extract_facts(&ExtractContext {
            shown,
            tracked: Some(shown),
            absolute: &root.join(shown),
            text,
            workspace_root: Some(root),
            path_exists: &|path| files.iter().any(|file| root.join(file) == path),
            read_file: &|_| None,
        })
    }

    fn modules(files: &[(&str, &str)]) -> Vec<ModuleGraphFacts> {
        let paths: Vec<&str> = files.iter().map(|(path, _)| *path).collect();
        files
            .iter()
            .map(|(shown, text)| extract(shown, text, &paths).unwrap())
            .collect()
    }

    fn analyze(files: &[(&str, &str)]) -> Vec<GraphFinding> {
        analyze_modules(&modules(files), &EntryPoints::default())
    }

    /// The places of each finding of `kind`, as `path:line`.
    fn places(findings: &[GraphFinding], kind: FindingKind) -> Vec<Vec<String>> {
        findings
            .iter()
            .filter(|finding| finding.kind == kind)
            .map(|finding| {
                let places = finding.places.iter();
                places
                    .map(|place| match place.line {
                        Some(line) => format!("{}:{line}", place.path),
                        None => place.path.clone(),
                    })
                    .collect()
            })
            .collect()
    }

    /// `code` with enough assignments below it to reach `lines` lines.
    fn padded(code: &str, lines: usize) -> String {
        let start = code.lines().count();
        let filler = (start..lines).map(|number| format!("FILLER_{number} = {number}\n"));
        std::iter::once(code.to_owned()).chain(filler).collect()
    }

    /// The target below the root, the symbol and the bound name of each import of `source`.
    fn resolved(
        shown: &str,
        source: &str,
        files: &[&str],
    ) -> Vec<(String, Option<String>, String)> {
        let facts = extract(shown, source, files).unwrap();
        facts
            .imports
            .into_iter()
            .map(|import| {
                let target = import.target.strip_prefix(ROOT).unwrap();
                (
                    target.to_str().unwrap().to_owned(),
                    import.name,
                    import.bound,
                )
            })
            .collect()
    }

    fn import(target: &str, name: Option<&str>, bound: &str) -> (String, Option<String>, String) {
        (target.into(), name.map(Into::into), bound.into())
    }

    #[test]
    fn supported_paths_are_python_modules_stubs_and_notebooks() {
        assert_eq!(PythonBackend.language(), GraphLanguage::Python);
        for path in ["a.py", "a.pyi", "a.ipynb", "A.PY", "a.IPYNB"] {
            assert!(PythonBackend.supports_path(Path::new(path)), "{path}");
        }
        for path in ["a.rs", "py", ".py", "a.pyc"] {
            assert!(!PythonBackend.supports_path(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn imports_resolve_to_a_submodule_before_a_symbol() {
        let files = [
            "pkg/__init__.py",
            "pkg/app.py",
            "pkg/util.py",
            "pkg/sub/__init__.py",
            "pkg/sub/inner.py",
            "pkg/sub/leaf.py",
        ];
        let absolute = "import os\nimport pkg.util\nimport pkg.sub as s\n\
                        from pkg import util, VERSION as V\nfrom pkg.sub.leaf import run\n\
                        from json import dumps\n";
        assert_eq!(
            resolved("pkg/app.py", absolute, &files),
            [
                import("pkg/util.py", None, "pkg.util"),
                import("pkg/sub/__init__.py", None, "s"),
                import("pkg/util.py", None, "util"),
                import("pkg/__init__.py", Some("VERSION"), "V"),
                import("pkg/sub/leaf.py", Some("run"), "run"),
            ]
        );
        let relative = "from . import leaf, NAME\nfrom .leaf import run\nfrom .. import util\n\
                        from ..util import go as g\nfrom ....... import nothing\n";
        assert_eq!(
            resolved("pkg/sub/inner.py", relative, &files),
            [
                import("pkg/sub/leaf.py", None, "leaf"),
                import("pkg/sub/__init__.py", Some("NAME"), "NAME"),
                import("pkg/sub/leaf.py", Some("run"), "run"),
                import("pkg/util.py", None, "util"),
                import("pkg/util.py", Some("go"), "g"),
            ]
        );
    }

    #[test]
    fn imports_resolve_without_init_files_and_from_source_folders() {
        let files = [
            "src/lib/__init__.py",
            "src/lib/core.py",
            "python/ext/__init__.py",
            "ns/part/mod.py",
            "ns/part/peer.py",
            "tests/test_core.py",
        ];
        assert_eq!(
            resolved(
                "tests/test_core.py",
                "from lib.core import f\nfrom lib import core\nimport ext\nimport ns.part.mod\n",
                &files
            ),
            [
                import("src/lib/core.py", Some("f"), "f"),
                import("src/lib/core.py", None, "core"),
                import("python/ext/__init__.py", None, "ext"),
                import("ns/part/mod.py", None, "ns.part.mod"),
            ]
        );
        assert_eq!(
            resolved(
                "ns/part/mod.py",
                "from . import peer\nfrom .peer import x\nfrom ns.part import peer as p\n\
                 from . import missing\n",
                &files
            ),
            [
                import("ns/part/peer.py", None, "peer"),
                import("ns/part/peer.py", Some("x"), "x"),
                import("ns/part/peer.py", None, "p"),
            ]
        );
    }

    #[test]
    fn module_names_start_at_the_outermost_package() {
        let files = [
            "src/lib/__init__.py",
            "src/lib/core.py",
            "script.py",
            "__init__.py",
        ];
        let name = |shown: &str| extract(shown, "", &files[..3]).unwrap().module_name;
        assert_eq!(name("src/lib/core.py").as_deref(), Some("lib.core"));
        assert_eq!(name("src/lib/__init__.py").as_deref(), Some("lib"));
        assert_eq!(name("script.py").as_deref(), Some("script"));
        let init = extract("src/lib/__init__.py", "", &files[..3]).unwrap();
        assert!(init.entry_points.is_init);
        assert_eq!(module_name(Path::new("/__init__.py"), Path::new("/")), None);
    }

    #[test]
    fn unread_init_parameters_come_only_from_production_code() {
        let source = "class Box:\n    def __init__(self, size):\n        self.size = size\n\n    def show(self):\n        return 1\n";
        let candidates = |shown: &str| {
            extract(shown, source, &[])
                .unwrap()
                .unread_init_candidates
                .len()
        };
        assert_eq!(candidates("pkg/box.py"), 1);
        assert_eq!(candidates("tests/box.py"), 0);
        assert_eq!(candidates("scripts/box.py"), 0);
    }

    #[test]
    fn cycles_follow_the_runtime_value_of_type_checking() {
        let cycle = |guard: &str| {
            let first = format!(
                "from typing import TYPE_CHECKING\nif {guard}:\n    from pkg.b import y\nx = 1\n"
            );
            let findings = analyze(&[
                ("pkg/__init__.py", ""),
                ("pkg/a.py", &first),
                ("pkg/b.py", "from pkg.a import x\ny = x\n"),
            ]);
            places(&findings, FindingKind::ImportCycle)
        };
        assert!(cycle("TYPE_CHECKING").is_empty());
        assert_eq!(cycle("not TYPE_CHECKING"), [["pkg/a.py:3", "pkg/b.py:1"]]);
    }

    #[test]
    fn an_import_past_a_facade_names_the_facade() {
        let findings = analyze(&[
            ("app/__init__.py", ""),
            ("app/main.py", "from lib.core import run\nrun()\n"),
            (
                "lib/__init__.py",
                "from lib.core import run\n__all__ = [\"run\"]\n",
            ),
            ("lib/core.py", "def run():\n    return 1\n"),
        ]);
        assert_eq!(
            places(&findings, FindingKind::BypassedPackageFacade),
            [["app/main.py:1"]]
        );
        let bypass = findings
            .iter()
            .find(|finding| finding.kind == FindingKind::BypassedPackageFacade);
        assert_eq!(bypass.unwrap().symbol.as_deref(), Some("lib"));
    }

    #[test]
    fn an_orphan_is_live_once_a_script_or_an_import_reaches_it() {
        let helper = padded("def run():\n    return 1\n", 15);
        let orphans = |app: &str, pyproject: &str| {
            let mut entry_points = EntryPoints::default();
            entry_points.collect_pyproject(pyproject);
            let modules = modules(&[
                ("pkg/__init__.py", ""),
                ("pkg/app.py", app),
                ("pkg/helper.py", &helper),
            ]);
            places(
                &analyze_modules(&modules, &entry_points),
                FindingKind::OrphanedModule,
            )
        };
        assert_eq!(orphans("x = 1\n", ""), [["pkg/helper.py"]]);
        assert!(orphans("x = 1\n", "[project.scripts]\ncli = \"pkg.helper:run\"\n").is_empty());
        for import in ["import pkg.helper\n", "from . import helper\n"] {
            assert!(orphans(import, "").is_empty(), "{import}");
        }
    }

    #[test]
    fn a_new_module_gives_an_old_import_its_edge() {
        let source = "from pkg import helper\n";
        let before = extract("pkg/app.py", source, &["pkg/__init__.py", "pkg/app.py"]).unwrap();
        assert_eq!(before.imports[0].name.as_deref(), Some("helper"));
        let helper = padded("def run():\n    return 1\n", 15);
        let after = analyze(&[
            ("pkg/__init__.py", ""),
            ("pkg/app.py", source),
            ("pkg/helper.py", &helper),
        ]);
        assert!(places(&after, FindingKind::OrphanedModule).is_empty());
    }

    #[test]
    fn symbol_findings_reach_the_graph() {
        let service = "def send(message):\n    return message\n\n\n\
                       class Client:\n    def send(self, message):\n        return send(message)\n";
        let helper = padded(
            "def _twice(value):\n    total = value + value\n    return total\n\n\n\
             def _log(value):\n    return print(value, flush=True)\n\n\n\
             def dead():\n    return None\n\n\n\
             def use(value):\n    _log(value)\n    return _twice(value)\n",
            30,
        );
        let findings = analyze(&[
            ("pkg/__init__.py", ""),
            ("pkg/app.py", "from pkg.helper import use\n\nuse(1)\n"),
            ("pkg/helper.py", &helper),
            ("pkg/service.py", service),
        ]);
        assert_eq!(
            places(&findings, FindingKind::DualSurfaceForwarder),
            [["pkg/service.py:6"]]
        );
        assert!(
            places(&findings, FindingKind::Unreferenced)
                .contains(&vec!["pkg/helper.py:10".to_owned()])
        );
        assert_eq!(
            places(&findings, FindingKind::SingleUseModule),
            [["pkg/helper.py", "pkg/app.py"]]
        );
        assert_eq!(
            places(&findings, FindingKind::SingleUseWrapper),
            [["pkg/helper.py:6", "pkg/helper.py:15"]]
        );
        assert_eq!(
            places(&findings, FindingKind::SingleUseHelper),
            [["pkg/helper.py:16", "pkg/helper.py:1"]]
        );
    }

    /// A notebook with one code cell for each of `cells`.
    fn notebook(cells: &[&str]) -> String {
        let cells: Vec<serde_json::Value> = cells
            .iter()
            .map(|source| {
                serde_json::json!({
                    "cell_type": "code",
                    "execution_count": null,
                    "metadata": {},
                    "outputs": [],
                    "source": source,
                })
            })
            .collect();
        serde_json::json!({
            "cells": cells, "metadata": {}, "nbformat": 4, "nbformat_minor": 5,
        })
        .to_string()
    }

    #[test]
    fn a_notebook_imports_the_modules_of_its_workspace() {
        let files = ["pkg/__init__.py", "pkg/load.py", "report.ipynb"];
        let text = notebook(&["%time load()\nfrom pkg.load import load", "def show(): ..."]);
        let facts = extract("report.ipynb", &text, &files).unwrap();
        assert_eq!(facts.imports.len(), 1);
        assert_eq!(facts.imports[0].target, Path::new("/work/pkg/load.py"));
        assert_eq!(facts.imports[0].line, 2);
        assert_eq!(facts.module_name.as_deref(), Some("report"));
        assert_eq!(facts.definitions[0].name, "show");
        assert!(facts.references.quoted.contains("load"));
        assert_eq!(extract("report.ipynb", "no JSON", &files), None);
    }

    #[test]
    fn database_facts_follow_edits_and_match_the_backend() {
        let mut files = vec![
            ("/work/pkg/__init__.py", String::new()),
            ("/work/pkg/app.py", "x = 1\n".to_owned()),
            (
                "/work/pkg/helper.py",
                padded("def run():\n    return 1\n", 15),
            ),
            ("/work/report.ipynb", notebook(&["import pkg.app"])),
        ];
        let system = TestSystem::default();
        system
            .memory_file_system()
            .write_files_all(files.iter().map(|(path, text)| (*path, text.as_str())))
            .unwrap();
        let mut db = ProjectDatabase::new(
            OverlaySystem::new(Arc::new(system)),
            SystemPath::new(ROOT),
            Environment::default(),
        )
        .unwrap();
        let known: BTreeSet<PathBuf> = files.iter().map(|(path, _)| PathBuf::from(path)).collect();
        let shown: Vec<&str> = files
            .iter()
            .map(|(path, _)| path.strip_prefix("/work/").unwrap())
            .collect();
        let read = |db: &ProjectDatabase| -> Vec<ModuleGraphFacts> {
            shown
                .iter()
                .map(|shown| {
                    let path = format!("{ROOT}/{shown}");
                    module_graph_facts_from_db(
                        db,
                        system_path_to_file(db, SystemPath::new(&path)).unwrap(),
                        shown,
                        Some(shown),
                        Path::new(&path),
                        &|path| known.contains(path),
                    )
                })
                .collect()
        };
        let from_text = |files: &[(&str, String)]| -> Vec<ModuleGraphFacts> {
            files
                .iter()
                .zip(&shown)
                .map(|((_, text), name)| extract(name, text, &shown).unwrap())
                .collect()
        };
        let orphans = |modules: &[ModuleGraphFacts]| {
            places(
                &analyze_modules(modules, &EntryPoints::default()),
                FindingKind::OrphanedModule,
            )
        };

        let before = read(&db);
        assert_eq!(before, from_text(&files));
        assert_eq!(orphans(&before), [["pkg/helper.py"]]);

        files[1].1 = "from pkg.helper import run\nx = run()\n".to_owned();
        db.set_text(SystemPath::new(files[1].0), Some(&files[1].1))
            .unwrap();
        let after = read(&db);
        assert_eq!(after, from_text(&files));
        assert!(orphans(&after).is_empty());
        assert_eq!(after[2], before[2]);

        db.set_text(SystemPath::new(files[1].0), None).unwrap();
        assert_eq!(read(&db), before);
    }
}
