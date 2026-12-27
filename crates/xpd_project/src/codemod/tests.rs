//! Codemods over whole workspaces: what they write, and what they refuse.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use tempfile::{TempDir, tempdir};
use xpd_fix::{Consent, FixError, SafeDeletion};
use xpd_python::{SynKind, parses_python};
use xpd_wire::Position;

use super::files::{
    ByteEdit, FileEdit, FileMutation, apply_byte_edits, checked_mutations, collect_python_files,
    is_valid_python_identifier, validate_python_syntax, write_python_files,
};
use super::python_workspace::{
    Edits, FilePlanCache, ParsedPythonFile, Sources, WorkspaceFixSite, WorkspaceIndex,
    can_plan_locally_cached, parse_python_workspace, plan_with_index, project_root,
    reconcile_workspace_fixes_parsed,
};
use super::single_file_rename::apply_rename_symbol;
use super::symbol_rename::{
    CollidingDefinition, RenameSite, collect_rename_symbol_evidence, find_generic_verb_collisions,
    plan_workspace_rename_symbol, public_top_level_definitions, top_level_def_name_at_line,
};

type Files<'a> = &'a [(&'a str, &'a str)];

const ROOT: &str = "/work";

fn sources(files: Files<'_>) -> Sources {
    files
        .iter()
        .map(|(path, text)| (Path::new(ROOT).join(path), ParsedPythonFile::parse(*text)))
        .collect()
}

/// The files that `edits` change, below `root`.
fn changed(root: &Path, before: Files<'_>, edits: &Edits) -> BTreeMap<String, String> {
    let texts: BTreeMap<PathBuf, &str> = before
        .iter()
        .map(|(path, text)| (root.join(path), *text))
        .collect();
    edits
        .iter()
        .map(|(path, edits)| {
            let after = apply_byte_edits(texts[path], edits);
            assert!(parses_python(&after), "{}:\n{after}", path.display());
            let shown = path.strip_prefix(root).unwrap().to_str().unwrap();
            (shown.to_owned(), after)
        })
        .collect()
}

fn owned(files: Files<'_>) -> BTreeMap<String, String> {
    files
        .iter()
        .map(|(path, text)| ((*path).to_owned(), (*text).to_owned()))
        .collect()
}

/// Plans the fix of the first node of `kind` in the first file, with and without an index.
fn planned(rule: &str, kind: SynKind, files: Files<'_>) -> Option<BTreeMap<String, String>> {
    let sources = sources(files);
    let path = Path::new(ROOT).join(files[0].0);
    let root = sources[&path].root();
    let node = root.dfs().find(|node| node.kind() == kind).unwrap();
    let index = WorkspaceIndex::build(&sources);
    let edits = plan_with_index(&sources, Some(&index), &path, rule, node);
    assert_eq!(edits, plan_with_index(&sources, None, &path, rule, node));
    let is_local = can_plan_locally_cached(rule, node, &FilePlanCache::new(root));
    assert!(is_local || edits.is_none(), "{rule} plans only with others");
    Some(changed(Path::new(ROOT), files, &edits?))
}

fn assert_refused(rule: &str, kind: SynKind, cases: &[Files<'_>]) {
    for files in cases {
        assert_eq!(planned(rule, kind, files), None, "{rule}: {files:#?}");
    }
}

#[test]
fn a_symbol_alias_goes_and_its_callers_use_the_target() {
    let files: Files<'_> = &[
        (
            "pkg/a.py",
            "__all__ = [\"Old\", \"New\"]\nclass New: ...\nOld = New  # legacy\nx = Old()\n",
        ),
        ("pkg/__init__.py", ""),
        ("pkg/b.py", "from .a import Old\ny = Old()\n"),
        ("pkg/c.py", "from pkg.a import Old as O\ny = O()\n"),
        ("pkg/d.py", "from pkg import a\ny = a.Old()\n"),
        ("pkg/e.py", "import pkg.a\ny = pkg.a.Old()\n"),
        ("pkg/f.py", "class Older: ...\n"),
    ];
    assert_eq!(
        planned(
            "symbol-alias",
            SynKind::Assignment,
            &[("a.py", "class New: ...\nOld = New\nx = Old()\n")]
        ),
        Some(owned(&[("a.py", "class New: ...\nx = New()\n")]))
    );
    let sources = sources(files);
    let path = Path::new(ROOT).join("pkg/a.py");
    let node = sources[&path]
        .root()
        .dfs()
        .filter(|node| node.kind() == SynKind::Assignment)
        .nth(1)
        .unwrap();
    let edits = plan_with_index(&sources, None, &path, "symbol-alias", node).unwrap();
    assert_eq!(
        changed(Path::new(ROOT), files, &edits),
        owned(&[
            (
                "pkg/a.py",
                "__all__ = [\"New\", \"New\"]\nclass New: ...\nx = New()\n"
            ),
            ("pkg/b.py", "from .a import New\ny = New()\n"),
            ("pkg/c.py", "from pkg.a import New as O\ny = O()\n"),
            ("pkg/d.py", "from pkg import a\ny = a.New()\n"),
            ("pkg/e.py", "import pkg.a\ny = pkg.a.New()\n"),
        ])
    );
}

#[test]
fn a_type_alias_and_an_empty_subclass_are_symbol_aliases() {
    assert_eq!(
        planned(
            "symbol-alias",
            SynKind::TypeAliasStatement,
            &[
                (
                    "a.py",
                    "class New: ...\ntype Old = New\ndef f(x: Old): ...\n"
                ),
                ("b.py", "from a import Old\nx: Old\n"),
            ]
        ),
        Some(owned(&[
            ("a.py", "class New: ...\ndef f(x: New): ...\n"),
            ("b.py", "from a import New\nx: New\n"),
        ]))
    );
    assert_eq!(
        planned(
            "symbol-alias",
            SynKind::ClassDefinition,
            &[("a.py", "class Old(New):  # why\n    pass\n\nx = Old()\n",)]
        ),
        None
    );
    assert_eq!(
        planned(
            "symbol-alias",
            SynKind::ClassDefinition,
            &[(
                "a.py",
                "from b import New\nclass Old(New): ...\n\nx = Old()\n"
            )]
        ),
        Some(owned(&[("a.py", "from b import New\n\nx = New()\n")]))
    );
    assert_refused(
        "symbol-alias",
        SynKind::TypeAliasStatement,
        &[
            &[("a.py", "class New: ...\ntype Old = list[New]\n")],
            &[("a.py", "class New: ...\ntype Old[T] = New\n")],
            &[
                ("a.py", "class New: ...\ntype Old = New\n"),
                ("b.py", "from a import Old\nOld.__value__\n"),
            ],
        ],
    );
}

#[test]
fn a_symbol_alias_that_other_code_can_reach_stays() {
    let source = "from b import New\nOld = New\n";
    assert_refused(
        "symbol-alias",
        SynKind::Assignment,
        &[
            &[("a.py", "Old = New\nfrom b import New\n")],
            &[("a.py", "from b import New\nx = 1; Old = New\n")],
            &[("a.py", "from b import New\nOld = New; x = 1\n")],
            &[("a.py", "from b import New\nOld = New\nOld = 1\n")],
            &[("a.py", "from b import New\nOld = New\nNew = 1\n")],
            &[("a.py", "from b import New\nOld = New\ndef f(New): ...\n")],
            &[("a.py", "from b import New\nOld = New\nx = 'Old'\n")],
            &[("a.py", "from b import New\nOld = New\neval('1')\n")],
            &[("a.py", "from b import New\nfrom c import *\nOld = New\n")],
            &[("a.py", "from b import New\nif New:\n    Old = New\n")],
            &[("a.py", source), ("c.py", "from a import *\n")],
            &[("a.py", source), ("c.py", "x = 'a:Old'\n")],
            &[("a.py", source), ("c.py", "x.Old\n")],
            &[
                ("a.py", source),
                ("c.py", "match x:\n    case y.Old: ...\n"),
            ],
            &[("a.py", source), ("c.py", "import a\na.Old = 1\n")],
            &[("a.py", source), ("c.py", "import a\na = 1\na.Old\n")],
            &[
                ("a.py", source),
                ("c.py", "import a\nmatch x:\n    case a.Old: ...\n"),
            ],
            &[
                ("a.py", source),
                ("c.py", "def f():\n    import a\n    a.Old\n"),
            ],
            &[("a.py", source), ("c.py", "import a\nexec('a')\n")],
            &[
                ("a.py", source),
                ("c.py", "def f():\n    from a import Old\n"),
            ],
            &[("a.py", source), ("c.py", "from a import Old\nNew = 1\n")],
            &[("a.py", source), ("c.py", "from a import Old\nOld = 1\n")],
            &[
                ("a.py", source),
                ("c.py", "from a import Old\n"),
                ("d.py", "from c import Old\n"),
            ],
        ],
    );
}

#[test]
fn callers_of_a_forwarding_function_call_its_target() {
    let target = "def new(a, *b): ...\n";
    let files = |wrapper: &str| format!("{target}{wrapper}\nx = old(1)\n");
    for wrapper in [
        "def old(a, *b):\n    return new(a, *b)\n",
        "def old(a: int, *b):\n    \"\"\"Doc.\"\"\"\n    return new(a, *b)\n",
        "def old(a, *b):\n    warnings.warn('old', DeprecationWarning)\n    return new(a, *b)\n",
        "@deprecated\ndef old(a, *b):\n    return new(a, *b)\n",
    ] {
        let wrapper = wrapper.replace("'old'", "'gone'");
        let source = files(&wrapper);
        let sources = sources(&[
            ("a.py", &source),
            ("b.py", "from a import old\nold(1, 2)\n"),
        ]);
        let path = Path::new(ROOT).join("a.py");
        let node = sources[&path]
            .root()
            .dfs()
            .filter(|node| node.kind() == SynKind::FunctionDefinition)
            .nth(1)
            .unwrap();
        let edits = plan_with_index(&sources, None, &path, "pass-through-function", node)
            .unwrap_or_else(|| panic!("{wrapper}"));
        assert_eq!(
            changed(
                Path::new(ROOT),
                &[
                    ("a.py", &source),
                    ("b.py", "from a import old\nold(1, 2)\n")
                ],
                &edits
            ),
            owned(&[
                ("a.py", &format!("{target}\nx = new(1)\n")),
                ("b.py", "from a import new\nnew(1, 2)\n"),
            ]),
            "{wrapper}"
        );
    }
}

#[test]
fn a_function_that_does_more_than_forward_stays() {
    let cases = [
        "def old(a):\n    return new(a, 1)\n",
        "def old(a, b):\n    return new(b, a)\n",
        "def old(a=1):\n    return new(a)\n",
        "def old(a, /):\n    return new(a)\n",
        "async def old(a):\n    return new(a)\n",
        "def old(new):\n    return new(new)\n",
        "def old(a):\n    log(a)\n    return new(a)\n",
        "def old(a):\n    warn('gone', UserWarning)\n    return new(a)\n",
        "def old(a):\n    return new.call(a)\n",
        "def old(a):\n    new(a)\n",
        "class A:\n    def old(a):\n        return new(a)\n",
    ];
    for case in cases {
        let source = format!("{case}from b import new\n");
        assert_eq!(
            planned(
                "pass-through-function",
                SynKind::FunctionDefinition,
                &[("a.py", &source)]
            ),
            None,
            "{case}"
        );
    }
    let other_parameters = "def old(a):\n    return new(a)\ndef new(a, b=1): ...\n";
    assert_refused(
        "pass-through-function",
        SynKind::FunctionDefinition,
        &[&[("a.py", other_parameters)]],
    );
    let later_target = "def old(a):\n    return new(a)\ndef new(a): ...\n";
    assert_eq!(
        planned(
            "pass-through-function",
            SynKind::FunctionDefinition,
            &[("a.py", later_target)]
        ),
        Some(owned(&[("a.py", "def new(a): ...\n")]))
    );
}

#[test]
fn a_private_name_becomes_public_and_the_exports_stay() {
    let rule = "module-private-name";
    assert_eq!(
        planned(
            rule,
            SynKind::FunctionDefinition,
            &[
                (
                    "pkg/a.py",
                    "import os\nLIMIT = 1\n_x = 2\ndef _load(): ...\nrows = _load()\n"
                ),
                ("pkg/__init__.py", "from .a import _load\n"),
                ("t.py", "import pkg.a\npkg.a._load()\n"),
            ]
        ),
        Some(owned(&[
            (
                "pkg/a.py",
                "import os\nLIMIT = 1\n_x = 2\ndef load(): ...\nrows = load()\n\n__all__ = [\"LIMIT\", \"os\", \"rows\"]\n"
            ),
            ("pkg/__init__.py", "from .a import load\n"),
            ("t.py", "import pkg.a\npkg.a.load()\n"),
        ]))
    );
    assert_eq!(
        planned(
            rule,
            SynKind::ClassDefinition,
            &[("a.py", "class _A: ...\n__all__ = [r\"_A\"]\n")]
        ),
        Some(owned(&[("a.py", "class A: ...\n__all__ = [r\"A\"]\n")]))
    );
    assert_refused(
        rule,
        SynKind::FunctionDefinition,
        &[
            &[("a.py", "@d\ndef _load(): ...\n")],
            &[("a.py", "def _load(): ...\nload = 1\n")],
            &[("a.py", "def _load(): ...\nprint(load)\n")],
            &[("a.py", "def __load(): ...\n")],
            &[("a.py", "def _class(): ...\n")],
            &[("a.py", "def _1(): ...\n")],
            &[("a.py", "def _load(): ...\nif x:\n    y = 1\n")],
            &[("a.py", "def _load(): ...\n__all__ = []\n__all__ += ['a']\n")],
            &[("a.py", "class A:\n    def _load(self): ...\n")],
            &[("a.py", "def _load(): ...\ndef f():\n    global _load\n")],
        ],
    );
}

#[test]
fn a_wildcard_import_lists_what_the_file_reads() {
    let kind = SynKind::ImportFromStatement;
    let plan = |files| planned("wildcard-import", kind, files);
    assert_eq!(
        plan(&[
            ("pkg/a.py", "from .b import *\nx = load(LIMIT, y=row)\n"),
            ("pkg/__init__.py", ""),
            (
                "pkg/b.py",
                "import os\nLIMIT = 1\ndef load(): ...\ndef y(): ...\n_z = 1\n"
            ),
        ]),
        Some(owned(&[(
            "pkg/a.py",
            "from .b import LIMIT, load\nx = load(LIMIT, y=row)\n"
        )]))
    );
    assert_eq!(
        plan(&[
            ("a.py", "from b import *\nx = _load()\n"),
            ("b.py", "__all__ = ['_load']\nif x:\n    def _load(): ...\n"),
        ]),
        Some(owned(&[("a.py", "from b import _load\nx = _load()\n")]))
    );
    let definitions = ("b.py", "def load(): ...\ndef save(): ...\n");
    assert_refused(
        "wildcard-import",
        kind,
        &[
            &[("a.py", "from numpy import *\nload()\n"), definitions],
            &[("a.py", "from b import *\n"), definitions],
            &[
                ("a.py", "from b import *\nfrom c import *\nload()\n"),
                definitions,
            ],
            &[
                ("a.py", "from b import *\n__all__ = ['x']\nload()\n"),
                definitions,
            ],
            &[("a.py", "from b import *\nload = load()\n"), definitions],
            &[
                ("a.py", "if x:\n    from b import *\nload()\n"),
                definitions,
            ],
            &[
                ("a.py", "from b import *\nload()\n"),
                ("b.py", "if x:\n    load = 1\n"),
            ],
            &[
                ("a.py", "from b import *\nload()\n"),
                ("b.py", "load = eval('1')\n"),
            ],
            &[
                ("a.py", "from b import *\nload()\n"),
                definitions,
                ("c.py", "from a import save\n"),
            ],
        ],
    );
}

#[test]
fn an_import_alias_goes_when_only_its_file_uses_it() {
    let kind = SynKind::AliasedImport;
    assert_eq!(
        planned(
            "import-alias",
            kind,
            &[(
                "mod.py",
                "from other import x as r\n\n__all__ = [r\"r\"]\n\ndef use():\n    return r()\n"
            )]
        ),
        Some(owned(&[(
            "mod.py",
            "from other import x\n\n__all__ = [r\"x\"]\n\ndef use():\n    return x()\n"
        )]))
    );
    assert_refused(
        "import-alias",
        kind,
        &[
            &[("a.py", "import b.c as d\nd()\n")],
            &[("a.py", "from b import c as d\nc = 1\n")],
            &[
                ("a.py", "from b import c as d\n"),
                ("e.py", "from a import d\n"),
            ],
            &[
                ("a.py", "from b import c as d\n"),
                ("e.py", "import a\na.d\n"),
            ],
            &[("a.py", "from b import c as d\n"), ("e.py", "x = 'a.d'\n")],
        ],
    );
}

#[test]
fn stub_importers_keep_an_alias_in_use() {
    let files = [
        ("a.py", "from b import c as d\n"),
        ("caller.PyI", "from a import d\n"),
        ("other.pyi", ""),
        ("module.PY", ""),
    ];
    let (_dir, root) = on_disk(&files);
    let paths = collect_python_files(&root).unwrap();
    assert_eq!(paths.len(), files.len());
    let texts: Vec<_> = paths
        .iter()
        .map(|path| fs::read_to_string(path).ok())
        .collect();
    let workspace = parse_python_workspace(&root, &paths, &texts);
    let site = WorkspaceFixSite {
        file: Path::new("a.py"),
        rule: "import-alias",
        position: Some(Position {
            line: 1,
            column: 15,
        }),
    };
    let mut scanned =
        parse_python_workspace(&root, &["a.py".into()], &[Some(files[0].1.to_owned())]);
    assert_eq!(
        reconcile_workspace_fixes_parsed(&root, &scanned, &[site]),
        [true]
    );
    scanned.read_stub_importers().unwrap();
    assert_eq!(
        reconcile_workspace_fixes_parsed(&root, &scanned, &[site]),
        [false]
    );
    assert_eq!(
        reconcile_workspace_fixes_parsed(&root, &workspace, &[site]),
        [false]
    );
}

#[test]
fn reconciling_finds_each_site_by_its_place() {
    let dir = tempdir().unwrap();
    let files = [
        ("a.py", "class New: ...\nOld = New\n"),
        ("b.py", "é = 1; from a import *\nNew()\n"),
        ("c.py", "from d import *\nload()\n"),
        ("d.py", "def load(): ...\n"),
    ];
    let paths: Vec<PathBuf> = files.iter().map(|(path, _)| path.into()).collect();
    let texts: Vec<_> = files
        .iter()
        .map(|(_, text)| Some((*text).to_owned()))
        .collect();
    let workspace = parse_python_workspace(dir.path(), &paths, &texts);
    let site = |file: &'static str, rule: &'static str, line, column| WorkspaceFixSite {
        file: Path::new(file),
        rule,
        position: Some(Position { line, column }),
    };
    let sites = [
        site("a.py", "symbol-alias", 2, 1),
        site("b.py", "wildcard-import", 1, 8),
        site("b.py", "wildcard-import", 1, 9),
        site("c.py", "wildcard-import", 1, 1),
        site("c.py", "wildcard-import", 9, 1),
        site("missing.py", "wildcard-import", 1, 1),
    ];
    let feasible = reconcile_workspace_fixes_parsed(dir.path(), &workspace, &sites);
    assert_eq!(feasible, [false, true, false, true, false, false]);
    assert!(reconcile_workspace_fixes_parsed(dir.path(), &workspace, &[]).is_empty());
}

#[test]
fn an_index_follows_a_file_that_changes() {
    let mut sources = sources(&[("a.py", "x = 1\n"), ("b.py", "import a\n"), ("c.py", "")]);
    let path = |name: &str| Path::new(ROOT).join(name);
    let mut index = WorkspaceIndex::build(&sources);
    let importers =
        |index: &WorkspaceIndex| index.importers(&path("a.py")).cloned().collect::<Vec<_>>();
    assert_eq!(importers(&index), vec![path("b.py")]);
    sources.insert(path("b.py"), ParsedPythonFile::parse("x = 1\n"));
    sources.insert(path("c.py"), ParsedPythonFile::parse("from a import x\n"));
    index.reindex_file(&path("b.py"), &sources);
    index.reindex_file(&path("c.py"), &sources);
    assert_eq!(importers(&index), vec![path("c.py")]);
    sources.remove(&path("c.py"));
    index.reindex_file(&path("c.py"), &sources);
    assert_eq!(importers(&index), Vec::<PathBuf>::new());
}

const PROJECT: (&str, &str) = (
    "pyproject.toml",
    "[project]\nname=\"example\"\nversion=\"1\"\n",
);
const ORDERS: (&str, &str) = ("pkg/orders.py", "def load(x):\n    return x + 1\n");

fn on_disk(files: Files<'_>) -> (TempDir, PathBuf) {
    let dir = tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    for (path, text) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    (dir, root)
}

/// Renames the first `definition` outside a string in the first of `files`.
fn renamed(
    files: Files<'_>,
    definition: &str,
    new_name: &str,
) -> anyhow::Result<BTreeMap<String, String>> {
    let (_dir, root) = on_disk(files);
    let (path, text) = files[0];
    let (start, _) = text
        .match_indices(definition)
        .find(|(start, _)| !text[..*start].ends_with('"'))
        .unwrap();
    let range = start..start + definition.len();
    let edits = plan_workspace_rename_symbol(&root, &root.join(path), &range, new_name)?;
    Ok(changed(&root, files, &edits))
}

fn rename_load(
    module: &str,
    others: Files<'_>,
    new_name: &str,
) -> anyhow::Result<BTreeMap<String, String>> {
    let mut files = vec![("pkg/orders.py", module), ("pkg/__init__.py", ""), PROJECT];
    for (path, text) in others {
        files.retain(|(known, _)| known != path);
        files.push((path, text));
    }
    renamed(&files, "load", new_name)
}

#[test]
fn a_rename_reaches_every_importer() {
    let after = rename_load(
        "\"\"\"load\"\"\"\n__all__ = [\"load\"]\ndef load(x):\n    return load(x - 1) if x else 1\n",
        &[
            ("README.md", "Use this package to load orders.\n"),
            (
                "pkg/__init__.py",
                "from .orders import load\n__all__ = [\"load\"]\n",
            ),
            ("app.py", "from pkg import load\nload(1)\n"),
            ("pkg/alias.py", "from pkg.orders import load as read\nread(1)\n"),
            ("pkg/member.py", "from pkg import orders\norders.load(1)\nx.load()\n"),
            ("pkg/dotted.py", "import pkg.orders\npkg.orders.load(1)\n"),
            (
                "pkg/c_lambda.py",
                "from pkg.orders import load\nreader = lambda x, load=load: load(x)\n",
            ),
            (
                "pkg/c_iter.py",
                "from pkg.orders import load\nassert [load for load in [load(2)]] == [3]\n",
            ),
            (
                "pkg/local.py",
                "from pkg.orders import load\ndef f(load):\n    return load\ndef g():\n    def load(): ...\n    return load\nload(load=1)\n",
            ),
        ],
        "load_orders",
    )
    .unwrap();
    assert_eq!(
        after,
        owned(&[
            (
                "pkg/orders.py",
                "\"\"\"load\"\"\"\n__all__ = [\"load_orders\"]\ndef load_orders(x):\n    return load_orders(x - 1) if x else 1\n"
            ),
            (
                "pkg/__init__.py",
                "from .orders import load_orders\n__all__ = [\"load_orders\"]\n"
            ),
            ("app.py", "from pkg import load_orders\nload_orders(1)\n"),
            (
                "pkg/alias.py",
                "from pkg.orders import load_orders as read\nread(1)\n"
            ),
            (
                "pkg/member.py",
                "from pkg import orders\norders.load_orders(1)\nx.load()\n"
            ),
            (
                "pkg/dotted.py",
                "import pkg.orders\npkg.orders.load_orders(1)\n"
            ),
            (
                "pkg/c_lambda.py",
                "from pkg.orders import load_orders\nreader = lambda x, load=load_orders: load(x)\n"
            ),
            (
                "pkg/c_iter.py",
                "from pkg.orders import load_orders\nassert [load for load in [load_orders(2)]] == [3]\n"
            ),
            (
                "pkg/local.py",
                "from pkg.orders import load_orders\ndef f(load):\n    return load\ndef g():\n    def load(): ...\n    return load\nload_orders(load=1)\n"
            ),
        ])
    );
}

#[test]
fn a_rename_keeps_the_prefix_of_an_exported_string() {
    let module = "__all__ = [r\"r\"]\n\ndef r():\n    return 1\n";
    for new_name in ["x", "b"] {
        assert_eq!(
            renamed(&[("mod.py", module)], "def r():\n    return 1", new_name).unwrap(),
            owned(&[(
                "mod.py",
                &format!("__all__ = [r\"{new_name}\"]\n\ndef {new_name}():\n    return 1\n")
            )])
        );
    }
}

#[test]
fn a_class_is_renamed_in_the_patterns_that_match_it() {
    let module =
        "class Load: ...\n\ndef f(x):\n    match x:\n        case Load(Load=1): return Load()\n";
    assert_eq!(
        renamed(&[("mod.py", module)], "Load", "Order").unwrap(),
        owned(&[(
            "mod.py",
            "class Order: ...\n\ndef f(x):\n    match x:\n        case Order(Load=1): return Order()\n"
        )])
    );
}

#[test]
fn a_rename_that_a_caller_could_miss_is_refused() {
    for (body, reason) in [
        (
            "class Reader:\n    load = staticmethod(load)\n",
            "class body",
        ),
        ("if True:\n    load_orders = None\n", "already bound"),
        (
            "def f():\n    load_orders = 1\n    return load\n",
            "already bound",
        ),
        ("def f():\n    global load\n", "global/nonlocal"),
        ("if True:\n    load = None\n", "rebound"),
        ("load = None\n", "multiple times"),
        ("x = 'load'\n", "string literal"),
        ("__all__ = ['load']\n__all__ += x\n", "dynamic `__all__`"),
        ("getattr(x, y)\n", "reflection"),
        ("from os import *\n", "reflection"),
    ] {
        let client = format!("from pkg.orders import load\n{body}");
        let error = rename_load(ORDERS.1, &[("pkg/client.py", &client)], "load_orders")
            .expect_err(body)
            .to_string();
        assert!(error.contains(reason), "{body}: {error}");
    }
    for (client, reason) in [
        ("from pkg.orders import *\n", "wildcard"),
        (
            "def f():\n    from pkg.orders import load\n",
            "non-top-level",
        ),
        ("def f():\n    import pkg.orders\n", "deferred"),
        ("from pkg import orders\norders.load = 1\n", "mutating"),
        ("from pkg import orders\ndel orders.load\n", "mutating"),
        ("from pkg import orders\nf(orders)\n", "escapes"),
        ("import pkg.orders\nf(pkg.orders)\n", "escapes"),
        ("from pkg import orders\norders = 1\n", "rebound"),
        ("from pkg import orders\ndef f(orders): ...\n", "rebound"),
        (
            "from pkg import orders\nmatch x:\n    case orders.load: ...\n",
            "rebound",
        ),
        (
            "import pkg.orders\nmatch x:\n    case pkg.orders.load: ...\n",
            "rebound",
        ),
        ("from pkg import orders\nx = 'load'\n", "string reference"),
        ("from pkg import orders\nhasattr(x, y)\n", "reflection"),
        ("patch('pkg.orders.load')\n", "qualified string"),
        ("run('pkg.orders:load')\n", "qualified string"),
        ("def load_orders(): ...\n", "public definition"),
    ] {
        let error = rename_load(ORDERS.1, &[("pkg/client.py", client)], "load_orders")
            .expect_err(client)
            .to_string();
        assert!(error.contains(reason), "{client}: {error}");
    }
}

#[test]
fn a_name_that_something_outside_python_uses_is_kept() {
    let scripts = "[project]\nname=\"example\"\n[project.scripts]\nload=\"pkg.orders:load\"\n";
    let notebook = r#"{"cells":[{"cell_type":"code","source":["from pkg.orders import load"]}]}"#;
    for (path, text) in [
        ("pyproject.toml", scripts),
        (
            "setup.cfg",
            "[options.entry_points]\nconsole_scripts =\n  l = pkg.orders:load\n",
        ),
        ("conf/train.yaml", "_target_: pkg.orders.load\n"),
        ("notes/demo.ipynb", notebook),
        ("pkg/orders.pyi", "def load(x: int) -> int: ...\n"),
        ("pkg/orders.PYI", "def load(x: int) -> int: ...\n"),
        ("docs/use.md", "    from pkg.orders import load\n"),
    ] {
        let error = rename_load(ORDERS.1, &[(path, text)], "load_orders")
            .expect_err(path)
            .to_string();
        assert!(error.contains("externally named"), "{path}: {error}");
    }
    assert!(
        rename_load(
            ORDERS.1,
            &[("README.md", "Now load orders.\n")],
            "load_orders"
        )
        .is_ok()
    );
}

#[test]
fn a_definition_that_cannot_be_renamed_is_refused() {
    for (module, new_name, reason) in [
        (ORDERS.1, "open now", "invalid Python identifier"),
        (ORDERS.1, "class", "invalid Python identifier"),
        (ORDERS.1, "load", "must differ"),
        ("def load(): ...\nopen(1)\n", "open", "already bound"),
        (
            "def load(): ...\ndef save(): ...\n",
            "save",
            "already bound",
        ),
        ("@d\ndef load(): ...\n", "read", "undecorated top-level"),
        (
            "class A:\n    def load(self): ...\n",
            "read",
            "undecorated top-level",
        ),
        ("load = 1\n", "read", "undecorated top-level"),
        (
            "def load(): ...\ndef load(): ...\n",
            "read",
            "multiple times",
        ),
        (
            "def load(): ...\ndef f():\n    from pkg.orders import load\n",
            "read",
            "from itself",
        ),
        (
            "def load(): ...\ndef f():\n    import pkg.orders\n    pkg.orders.load()\n",
            "read",
            "from itself",
        ),
        (
            "from hamilton import driver\ndef load(): ...\n",
            "read",
            "Hamilton",
        ),
        (
            "import hamilton.driver\ndef load(): ...\n",
            "read",
            "Hamilton",
        ),
        ("def load(): ...\nglobals()\n", "read", "reflection"),
        (
            "def load(): ...\n__all__ = names\n",
            "read",
            "dynamic `__all__`",
        ),
        (
            "def load(): ...\nx = {'load': 1}\n",
            "read",
            "string literal",
        ),
        ("def load(): ...\ndef f(:\n", "read", "reflection"),
    ] {
        let error = rename_load(module, &[], new_name)
            .expect_err(module)
            .to_string();
        assert!(error.contains(reason), "{module}: {error}");
    }
    let client = (
        "pkg/client.py",
        "from pkg.orders import load\nopen(load(2))\n",
    );
    let error = rename_load(ORDERS.1, &[client], "open")
        .unwrap_err()
        .to_string();
    assert!(error.contains("already bound in caller"), "{error}");
}

#[test]
fn a_reexport_blocks_the_rename_of_what_it_passes_on() {
    let facade = ("pkg/__init__.py", "from .orders import load\n");
    for (client, reason) in [
        ("from pkg import *\n", "wildcard"),
        ("from pkg import load\nload_orders = 1\n", "already bound"),
        ("import pkg\npkg.load = 1\n", "mutating"),
    ] {
        let error = rename_load(ORDERS.1, &[facade, ("app.py", client)], "load_orders")
            .expect_err(client)
            .to_string();
        assert!(error.contains(reason), "{client}: {error}");
    }
    let after = rename_load(
        ORDERS.1,
        &[
            facade,
            ("api/__init__.py", "from pkg import load\n"),
            ("app.py", "import api\napi.load(1)\n"),
        ],
        "load_orders",
    )
    .unwrap();
    assert_eq!(after["api/__init__.py"], "from pkg import load_orders\n");
    assert_eq!(after["app.py"], "import api\napi.load_orders(1)\n");
}

#[test]
fn a_generic_verb_names_its_other_definitions() {
    let dir = tempdir().unwrap();
    let files = [
        ("a.py", "@d\ndef load(): ...\ndef _run(): ...\n"),
        ("./b.py", "\nclass load: ...\n"),
        ("tests/c.py", "def load(): ...\n"),
        ("d.py", "from a import load\ndef save(): ...\n"),
    ];
    let paths: Vec<PathBuf> = files.iter().map(|(path, _)| path.into()).collect();
    let texts: Vec<_> = files
        .iter()
        .map(|(_, text)| Some((*text).to_owned()))
        .collect();
    let workspace = parse_python_workspace(dir.path(), &paths, &texts);
    let sites = [
        (Path::new("a.py"), 2),
        (Path::new("a.py"), 1),
        (Path::new("d.py"), 2),
    ];
    let found = find_generic_verb_collisions(dir.path(), &workspace, &sites);
    let collision = found[0].as_ref().unwrap();
    assert_eq!(collision.others, [(PathBuf::from("./b.py"), 2)]);
    assert_eq!(collision.note(), "Also defined publicly in b.py.");
    assert_eq!(
        collision.related_message(),
        "Also defines public `load` in workspace"
    );
    assert_eq!(found[1..], [None, None]);
}

#[test]
fn definitions_are_public_by_name_or_by_dunder_all() {
    let definitions = |source: &str| {
        let file = ParsedPythonFile::parse(source);
        public_top_level_definitions(file.root())
    };
    let source =
        "import a\ndef b(): ...\n@d\nclass C: ...\ndef _e(): ...\nif x:\n    def f(): ...\n";
    assert_eq!(
        definitions(source),
        [("b".to_owned(), 2), ("C".to_owned(), 4)]
    );
    let source = format!("{source}__all__ = ['_e', 'a']\n");
    assert_eq!(definitions(&source), [("_e".to_owned(), 5)]);
    let file = ParsedPythonFile::parse(source);
    let name_at = |line| top_level_def_name_at_line(file.root(), line);
    assert_eq!(name_at(4).as_deref(), Some("C"));
    assert_eq!((name_at(0), name_at(3), name_at(7)), (None, None, None));
}

#[test]
fn evidence_shows_who_uses_a_name_and_which_names_are_free() {
    let (_dir, root) = on_disk(&[
        ("pkg/orders.py", "def load(): ...\ndef load_daily(): ...\n"),
        ("pkg/__init__.py", "from .orders import load\n"),
        ("pkg/rows.py", "def load(): ...\n"),
        ("report.py", "from pkg.orders import load as read_sales\n"),
        (
            "job.py",
            "from pkg import orders\ndef daily_margin():\n    orders.load()\n",
        ),
        ("idle.py", "from pkg import orders\n"),
    ]);
    let paths = [PathBuf::from(".")];
    let site = |range| RenameSite {
        file: Path::new("pkg/orders.py"),
        range,
    };
    let found = collect_rename_symbol_evidence(
        &root,
        &paths,
        &[site(&(0..15)), site(&(4..8)), site(&(0..3))],
    );
    let evidence = found[0].as_ref().unwrap();
    assert_eq!(evidence.defining_module.as_deref(), Some("pkg.orders"));
    assert_eq!(
        evidence.colliding_definitions,
        [CollidingDefinition {
            file: "pkg/rows.py".to_owned(),
            module: Some("pkg.rows".to_owned()),
            line: 1,
        }]
    );
    assert_eq!(evidence.re_exports, ["pkg/__init__.py"]);
    assert_eq!(evidence.callers, ["job.py", "report.py"]);
    assert_eq!(
        evidence.suggested_names,
        ["load_orders", "load_margin", "load_sales"]
    );
    assert_eq!(found[1], found[0]);
    assert_eq!(found[2], None);
}

/// Renames the variable of the occurrence `nth` of `old`.
fn rename_local(source: &str, nth: usize, new_name: &str) -> anyhow::Result<String> {
    let file = ParsedPythonFile::parse(source);
    let range = file
        .root()
        .dfs()
        .filter(|node| node.kind() == SynKind::Identifier && node.text() == "old")
        .nth(nth)
        .unwrap()
        .range();
    let edits = apply_rename_symbol(file.root(), &range, new_name)?;
    Ok(apply_byte_edits(source, &edits))
}

#[test]
fn a_local_rename_respects_every_scope() {
    for (source, nth, after) in [
        (
            "old = 99\n\ndef compute(x):\n    old = x * 2\n    def inner(a=old):\n        old = 10\n        return a + old\n    def closure():\n        return old + 1\n    return inner() + closure() + helper(old=old)\n\ndef other():\n    old = 5\n    return old\n",
            1,
            "old = 99\n\ndef compute(x):\n    price = x * 2\n    def inner(a=price):\n        old = 10\n        return a + old\n    def closure():\n        return price + 1\n    return inner() + closure() + helper(old=price)\n\ndef other():\n    old = 5\n    return old\n",
        ),
        (
            "old = 0\ndef f(old, /):\n    return old + 1\n",
            1,
            "old = 0\ndef f(price, /):\n    return price + 1\n",
        ),
        (
            "def f(*old):\n    return old\n",
            0,
            "def f(*price):\n    return price\n",
        ),
        (
            "def f(old):\n    return [old * 2 for old in old]\n",
            2,
            "def f(old):\n    return [price * 2 for price in old]\n",
        ),
        (
            "def f(a):\n    [(old := b) for b in a]\n    return old\n",
            0,
            "def f(a):\n    [(price := b) for b in a]\n    return price\n",
        ),
        (
            "def f():\n    old = 1\n    def g(price):\n        return price\n    return old\n",
            0,
            "def f():\n    price = 1\n    def g(price):\n        return price\n    return price\n",
        ),
        (
            "def f():\n    def old(): ...\n    return old()\n",
            0,
            "def f():\n    def price(): ...\n    return price()\n",
        ),
    ] {
        assert_eq!(rename_local(source, nth, "price").unwrap(), after);
    }
}

#[test]
fn a_local_rename_that_other_code_could_see_is_refused() {
    for (source, reason) in [
        ("def f(old):\n    return old\n", "keyword"),
        ("def f(*, old=1):\n    return old\n", "keyword"),
        ("fn = lambda old: old + 1\n", "keyword"),
        ("old = 1\n", "module-level"),
        ("def old(): ...\n", "module-level"),
        ("class A:\n    old = 1\n", "class member"),
        ("class A:\n    def old(self): ...\n", "class member"),
        (
            "class A:\n    @staticmethod\n    def old(): ...\n",
            "decorated",
        ),
        ("from a import old\n", "imported"),
        ("print(old)\n", "not a local declaration"),
        ("def f():\n    global old\n", "global"),
        ("def f():\n    import a as old\n    old = 1\n", "imported"),
        (
            "def f(price):\n    old = 1\n    return old + price\n",
            "same scope",
        ),
        (
            "def f():\n    old = 1\n    def g():\n        price = 2\n        return old + price\n",
            "captured by a local",
        ),
        (
            "price = 1\ndef f():\n    old = 1\n    def g():\n        return price\n    return old\n",
            "would capture",
        ),
        (
            "def f():\n    old = 1\n    def g():\n        nonlocal old\n        old = 2\n",
            "global/nonlocal",
        ),
        (
            "def f():\n    old = 1\n    def g():\n        global price\n        price = 1\n    class A:\n        old = old\n",
            "class body",
        ),
        (
            "def f():\n    old = 1\n    return eval('old')\n",
            "dynamic scope",
        ),
    ] {
        let error = rename_local(source, 0, "price")
            .expect_err(source)
            .to_string();
        assert!(error.contains(reason), "{source}: {error}");
    }
    assert!(rename_local("def f(old, /): ...\n", 0, "class").is_err());
    assert!(rename_local("def f(old, /): ...\n", 0, "old").is_err());
}

#[test]
fn a_string_is_renamed_to_a_literal() {
    let source = "x = 'old'\n";
    let file = ParsedPythonFile::parse(source);
    let edits = apply_rename_symbol(file.root(), &(4..9), " new ").unwrap();
    assert_eq!(apply_byte_edits(source, &edits), "x = \"new\"\n");
    assert!(apply_rename_symbol(file.root(), &(4..9), "a\nb").is_err());
    assert!(apply_rename_symbol(file.root(), &(4..8), "new").is_err());
}

fn byte_edit(start: usize, end: usize, replacement: &str) -> ByteEdit {
    ByteEdit {
        start,
        end,
        replacement: replacement.to_owned(),
    }
}

#[test]
fn insertions_at_one_offset_keep_their_order() {
    let edits = [
        byte_edit(0, 0, "from pkg._a import a\n"),
        byte_edit(0, 0, "from pkg._b import b\n"),
        byte_edit(0, 0, "from pkg._a import a\n"),
        byte_edit(4, 7, "alpha()"),
        byte_edit(4, 7, "beta()"),
    ];
    assert_eq!(
        apply_byte_edits("x = a() + b()\n", &edits),
        "from pkg._a import a\nfrom pkg._b import b\nx = alpha() + b()\n"
    );
    let mixed = [byte_edit(0, 0, "pre:"), byte_edit(0, 5, "body")];
    assert_eq!(apply_byte_edits("hello", &mixed), "pre:body");
    let overlapping = [
        byte_edit(0, 3, "x"),
        byte_edit(2, 4, "y"),
        byte_edit(4, 9, "z"),
    ];
    assert_eq!(apply_byte_edits("hello", &overlapping), "heyo");
}

#[test]
fn a_deletion_needs_consent() {
    let path = Path::new("a.py");
    let edits = [byte_edit(0, 6, "")];
    let edit = [FileMutation::Edit(path, "a = 1\nb = 2\n", &edits)];
    assert!(matches!(
        checked_mutations(&edit, Consent::None),
        Err(FixError::NeedsPlan(_))
    ));
    let consent = Consent::Safe(SafeDeletion::Inlined);
    assert!(checked_mutations(&edit, consent).is_ok());
    let delete = [FileMutation::Delete(path)];
    assert!(checked_mutations(&delete, Consent::None).is_err());
    assert!(checked_mutations(&delete, consent).is_ok());
    assert_eq!(checked_mutations(&[], consent), Err(FixError::Empty));
}

#[test]
fn files_are_written_together_or_not_at_all() {
    let (_dir, root) = on_disk(&[
        ("a.py", "x = 1\n"),
        ("b.py", "y = 1\n"),
        ("c.txt", ""),
        (".venv/pyvenv.cfg", ""),
        (".venv/d.py", ""),
    ]);
    let (a, b, new) = (root.join("a.py"), root.join("b.py"), root.join("new.py"));
    let mut found = collect_python_files(&root).unwrap();
    found.sort();
    assert_eq!(found, [a.clone(), b.clone()]);
    let edit = |path, before, after| FileEdit {
        path,
        before,
        after,
    };
    let valid = edit(&a, Some("x = 1\n"), Some("x = 2\n"));
    let invalid = edit(&b, Some("y = 1\n"), Some("y = \n"));
    let error = write_python_files(&root, &[valid, invalid]).unwrap_err();
    assert!(error.to_string().contains("b.py"), "{error}");
    let stale = edit(&b, Some("y = 0\n"), Some("y = 2\n"));
    assert!(write_python_files(&root, &[valid, stale]).is_err());
    let outside = edit(Path::new("/outside.py"), None, Some(""));
    assert!(write_python_files(&root, &[valid, outside]).is_err());
    assert_eq!(fs::read_to_string(&a).unwrap(), "x = 1\n");
    let gone = edit(&b, Some("y = 1\n"), None);
    let added = edit(&new, None, Some("z = 1\n"));
    write_python_files(&root, &[valid, gone, added]).unwrap();
    assert_eq!(fs::read_to_string(&a).unwrap(), "x = 2\n");
    assert_eq!(fs::read_to_string(&new).unwrap(), "z = 1\n");
    assert!(!b.exists());
}

#[test]
fn a_project_root_holds_every_path() {
    let (_dir, root) = on_disk(&[
        ("work/a.py", ""),
        ("lib/pkg/__init__.py", ""),
        ("lib/pkg/b.py", ""),
    ]);
    let work = root.join("work");
    let of = |paths: &[&str]| {
        let paths: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
        project_root(&work, &paths)
    };
    assert_eq!(of(&["a.py"]).unwrap(), work);
    assert_eq!(of(&["../lib/pkg/b.py"]).unwrap(), root.join("lib"));
    assert_eq!(of(&["a.py", "../lib/pkg/b.py"]).unwrap(), root);
    assert!(of(&[]).is_err());
    assert!(of(&["missing.py"]).is_err());
}

#[test]
fn identifiers_and_syntax_follow_python() {
    for (name, is_valid) in [
        ("a_1", true),
        ("_", true),
        ("größe", true),
        ("match", true),
        ("1a", false),
        ("a-b", false),
        ("class", false),
        ("", false),
    ] {
        assert_eq!(is_valid_python_identifier(name), is_valid, "{name}");
    }
    assert!(validate_python_syntax(Path::new("a.py"), "x = 1\n").is_ok());
    let error = validate_python_syntax(Path::new("a.py"), "x =\n").unwrap_err();
    assert!(error.to_string().contains("rewritten a.py"), "{error}");
}
