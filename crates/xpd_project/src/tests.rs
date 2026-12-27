//! Project-level tests with independent disk and in-memory snapshots.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use ruff_db::system::walk_directory::WalkState;
use ruff_db::system::{System, SystemPath};
use serde_json::{Value, json};
use tempfile::tempdir;
use xpd_fix::{Finding, Recheck, Rejection, Verifier};
use xpd_graph::{EntryPoints, FindingKind};
use xpd_wire::Severity;

use crate::audit::{IssueRecord, build_report, diff_issue_records, summarize_records};
use crate::dependency_use::{find_unused_dependencies, requirement_name};
use crate::discovery::{Listing, files_under, is_python_or_notebook};
use crate::git_tree::{GitTreeSystem, Tree, git_repository};
use crate::graph::{
    ExtractedFileFacts, build_python_map_snapshot, evaluate_graph, extract_file_facts,
    resolve_python_modules,
};
use crate::map::build_codebase_map;
use crate::notebook::{NotebookEditError, NotebookFile};
use crate::package_check::{Calls, configured_tools, nearest_pyproject};
use crate::recheck::ProjectRecheck;
use crate::venv::{Venv, project_python_from};
use crate::version::Version;

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn notebook(first: &str, second: &str) -> String {
    json!({
        "nbformat":4, "nbformat_minor":4, "metadata":{"project":"test"},
        "cells":[
            {"cell_type":"markdown","metadata":{},"source":["import ignored"]},
            {"cell_type":"code","metadata":{"tags":["keep"]},"execution_count":1,
             "outputs":[{"output_type":"stream","name":"stdout","text":["saved"]}],"source":[first]},
            {"cell_type":"code","metadata":{},"execution_count":null,"outputs":[],"source":[second]}
        ]
    }).to_string()
}

#[test]
fn notebooks_preserve_non_code_and_reject_cross_cell_batches_atomically() {
    let json = notebook("x = 1", "print(x)");
    let before: Value = serde_json::from_str(&json).unwrap();
    let mut book = NotebookFile::from_json(&json).unwrap();
    assert_eq!(book.source_code(), "x = 1\nprint(x)\n");
    assert_eq!(book.cell_for_line(1).unwrap().cell, 2);
    assert_eq!(book.cell_for_line(2).unwrap().cell, 3);
    assert_eq!(book.cell_offsets().ranges().count(), 2);
    let view = book.syntax_view();
    let _source = book.file_source(&view);
    let bad = book.apply_edits(&[(0..1, "z".into()), (4..7, "2".into())]);
    assert!(matches!(bad, Err(NotebookEditError::CrossCell(_))));
    assert_eq!(book.source_code(), "x = 1\nprint(x)\n");
    let edited = book.apply_edits(&[(4..5, "12".into())]).unwrap();
    let after: Value = serde_json::from_str(&edited).unwrap();
    for field in [
        "/metadata",
        "/cells/0",
        "/cells/1/outputs",
        "/cells/1/metadata",
        "/cells/2",
    ] {
        assert_eq!(before.pointer(field), after.pointer(field), "{field}");
    }
    assert_eq!(
        NotebookFile::from_json(&edited).unwrap().source_code(),
        "x = 12\nprint(x)\n"
    );
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "tag.gpgSign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[test]
fn reads_committed_blobs_by_branch_tag_parent_and_id_without_changing_the_checkout() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "--quiet", "--initial-branch=main"]);
    write(root, "pkg/nested/a.py", "old");
    write(root, "data.ipynb", &notebook("x = 1", "print(x)"));
    fs::write(root.join("raw"), [255]).unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    let id = git(root, &["rev-parse", "HEAD"]);
    git(root, &["branch", "base"]);
    git(root, &["tag", "-a", "v1", "-m", "annotated"]);
    write(root, "pkg/nested/a.py", "new");
    git(root, &["commit", "-qam", "second"]);
    write(root, "pkg/nested/a.py", "unsaved");
    write(root, "extra", "untracked");
    assert_eq!(
        git_repository(&root.join("pkg")),
        Some(fs::canonicalize(root).unwrap())
    );
    let file = SystemPath::new("pkg/nested/a.py");
    for rev in ["HEAD~1", "HEAD^", "base", "v1", &id, &id[..10]] {
        let tree = GitTreeSystem::from_commit(root, rev).unwrap();
        assert_eq!(tree.read_to_string(file).unwrap(), "old", "{rev}");
    }
    let tree = GitTreeSystem::from_commit(root, "main").unwrap();
    assert_eq!(tree.read_to_string(file).unwrap(), "new");
    assert!(tree.is_directory(SystemPath::new("pkg/nested")));
    assert!(!tree.path_exists(SystemPath::new("extra")));
    assert!(tree.is_file(SystemPath::new("raw")));
    assert!(tree.read_to_string(SystemPath::new("raw")).is_err());
    let absolute = tree.current_directory().join("pkg/nested/a.py");
    assert!(tree.is_same_file(&absolute, file).unwrap());
    assert_eq!(tree.dyn_clone().canonicalize_path(file).unwrap(), absolute);
    assert!(tree.as_writable().is_none());
    assert_eq!(
        tree.read_directory(SystemPath::new("pkg")).unwrap().count(),
        1
    );
    let found = Mutex::new(Vec::new());
    tree.walk_directory(tree.current_directory()).run(|| {
        Box::new(|entry| {
            found.lock().unwrap().push(entry.unwrap().into_path());
            WalkState::Continue
        })
    });
    assert!(found.into_inner().unwrap().contains(&absolute));
    assert_eq!(
        tree.read_to_notebook(SystemPath::new("data.ipynb"))
            .unwrap()
            .source_code(),
        "x = 1\nprint(x)\n"
    );
    assert!(GitTreeSystem::from_commit(root, "HEAD~2").is_err());
    assert!(GitTreeSystem::from_commit(root, "missing").is_err());
    assert_eq!(
        fs::read_to_string(root.join("pkg/nested/a.py")).unwrap(),
        "unsaved"
    );
}

fn listing(root: &Path) -> Listing {
    Listing::of(
        &[root.to_owned()],
        Tree {
            top: Some(root),
            shown_from: Some(root),
        },
        Some(root),
    )
}

#[test]
fn discovery_checks_case_skips_venvs_and_refreshes_between_surveys() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write(root, "Pkg/__init__.py", "");
    write(root, "env/pyvenv.cfg", "");
    write(root, "env/ignored.py", "");
    write(root, "book.ipynb", "raw");
    write(root, ".ignore", "excluded.py\n");
    write(root, "excluded.py", "");
    let list = listing(root);
    assert!(list.exists(&root.join("Pkg/__init__.py")));
    assert!(!list.exists(&root.join("pkg/__init__.py")));
    assert_eq!(list.repo_file("book.ipynb").as_deref(), Some("raw"));
    assert_eq!(list.repo_texts(is_python_or_notebook).len(), 2);
    assert_eq!(
        files_under(root, &[".".into(), "Pkg".into()], is_python_or_notebook)
            .unwrap()
            .len(),
        2
    );
    write(root, "new.py", "x = 1");
    assert_eq!(listing(root).repo_texts(is_python_or_notebook).len(), 3);
}

fn distribution(root: &Path, name: &str, module: &str) -> PathBuf {
    let info = root.join(format!(
        ".venv/lib/python3.13/site-packages/{name}-1.2.0.dist-info"
    ));
    write(&info, "top_level.txt", module);
    info
}

#[test]
fn installed_distributions_use_wheel_records_entry_points_and_local_editables() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write(root, ".venv/bin/python", "");
    let info = distribution(root, "my_lib", "library");
    write(
        &info,
        "entry_points.txt",
        "[console_scripts]\nrun-me = library:main\n[pytest11]\ntest = library.plugin\n",
    );
    let editable = distribution(root, "edit", "unwanted");
    write(root, "my project/src/pkg/__init__.py", "");
    let url = format!("file://localhost{}/my%20project", root.display());
    write(
        &editable,
        "direct_url.json",
        &json!({"url":url,"dir_info":{"editable":true}}).to_string(),
    );
    write(
        root,
        ".venv/Lib/site-packages/wheel-3.0rc1.dist-info/RECORD",
        "example.py,,\nsub/__init__.py,,\n__editable_hook.py,,\n",
    );
    let installed = Venv::find_from(&root.join("src")).unwrap().distributions();
    assert_eq!(project_python_from(root), root.join(".venv/bin/python"));
    assert_eq!(
        installed.version("MY-LIB"),
        Some(&"1.2".parse::<Version>().unwrap())
    );
    assert_eq!(installed.version("library"), installed.version("my.lib"));
    assert_eq!(installed.modules_of("edit").unwrap(), ["pkg"]);
    assert_eq!(installed.modules_of("wheel").unwrap(), ["example", "sub"]);
    assert_eq!(installed.version("sub").unwrap().to_string(), "3.0");
    let points = installed.entry_points_of("my-lib").unwrap();
    assert!(points.plugin);
    assert_eq!(points.scripts, ["run-me"]);
    assert!(installed.version("missing").is_none());
}

#[test]
fn unused_dependencies_account_for_imports_strings_tools_scripts_plugins_and_required_packages() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    for name in [
        "used", "other", "quoted", "cli", "plugin", "tool", "extra", "ignored", "nb",
    ] {
        let path = distribution(root, name, &format!("{name}_module"));
        match name {
            "cli" => write(
                &path,
                "entry_points.txt",
                "[console_scripts]\ncommand-name = cli_module:main",
            ),
            "plugin" => write(&path, "entry_points.txt", "[pytest11]\nfoo = plugin_module"),
            _ => {}
        }
    }
    write(
        root,
        "pyproject.toml",
        "[project]\ndependencies=['used', 'other', 'quoted', 'cli', 'plugin', 'tool', 'extra', 'absent', 'nb']\n[project.optional-dependencies]\ndev=['ignored>=2']\n[tool.tool]\n",
    );
    write(
        root,
        "app.py",
        "import used_module.lib as ul\nfrom other_module import name\nmod = 'quoted_module.util'\nfrom .ignored_module import local",
    );
    write(root, "book.ipynb", &notebook("import nb_module", "x = 0"));
    write(root, ".github/workflows/test.yml", "run: command-name");
    write(root, "tests/test_ignored.py", "import ignored_module");
    let installed = Venv::find_from(root).unwrap().distributions();
    let unused =
        find_unused_dependencies(&installed, root, &HashSet::from(["extra".to_owned()])).unwrap();
    assert_eq!(unused.len(), 1, "{unused:?}");
    assert_eq!(unused[0].declaration.name, "ignored");
    assert_eq!(unused[0].declaration.line, 4);
    assert_eq!(unused[0].file, Path::new("pyproject.toml"));
    assert!(unused[0].message().contains("ignored_module"));
    assert_eq!(
        requirement_name(" My-Pkg.core[dev] >= 1 ; python_version > '3'"),
        "My-Pkg.core"
    );
    assert_eq!(
        nearest_pyproject(&root.join("tests")),
        Some(root.join("pyproject.toml"))
    );
    assert_eq!(
        configured_tools("[tool.mypy.options]\n[tool.ty]"),
        ["mypy", "ty"]
    );
}

#[test]
fn bottleneck_matches_the_pack_shape_including_nested_string_arguments() {
    let check = |text| Calls::find(Path::new("app.py"), None, text).entries().len();
    for text in [
        "df.std()",
        "df.var(skipna=True)",
        "df.median()",
        "a.min()",
        "frame.max()",
        "df.agg(['mean','median'])",
        "df.aggregate({'price': 'max'})",
        "df.agg(f='min')",
        "np.array(x).std()",
    ] {
        assert_eq!(check(text), 1, "{text}");
    }
    for text in [
        "min(df)",
        "df.sum()",
        "np.std(x)",
        "numpy.max(x)",
        "math.min(x)",
        "statistics.median(x)",
        "builtins.max(x)",
        "df.std(skipna=False)",
        "df.agg('max', skipna=False)",
        "df.agg('mean')",
        "df.agg(r'min')",
        "df.aggregate('minimum')",
        "df.groupby(x).max()",
        "df. rolling (3).std()",
        "df.resample('s').min()",
        "df.expanding().var()",
        "df.ewm(span=2).median()",
    ] {
        assert_eq!(check(text), 0, "{text}");
    }
    let root = Path::new("/app");
    let mut calls = Calls::find(&root.join("b.py"), Some(root), "df.var(); df.std()");
    calls.merge(Calls::find(&root.join("a.py"), Some(root), "\ndf.max()"));
    let cached = Calls::from_entries(calls.entries());
    let seen = cached.get("pandas", "missing-bottleneck").unwrap();
    assert_eq!(seen.count, 3);
    assert_eq!(seen.first_in(root), "a.py:2");
}

fn extract(root: &Path, sources: &[(&str, &str)]) -> Vec<ExtractedFileFacts> {
    let files: BTreeMap<_, _> = sources
        .iter()
        .map(|(path, text)| (root.join(path), *text))
        .collect();
    sources
        .iter()
        .filter_map(|(path, text)| {
            extract_file_facts(
                path,
                Some(path),
                &root.join(path),
                text,
                Some(root),
                &|p| files.contains_key(p),
                &|p| files.get(p).map(|s| (*s).to_owned()),
            )
        })
        .collect()
}

#[test]
fn cached_python_imports_follow_added_and_removed_files_in_graph_and_map() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let sources = extract(
        root,
        &[
            ("a.py", "import b"),
            ("book.ipynb", &notebook("%time 1", "import b")),
        ],
    );
    let mut files: Vec<ExtractedFileFacts> =
        serde_json::from_slice(&serde_json::to_vec(&sources).unwrap()).unwrap();
    assert_eq!(files.len(), 2);
    assert!(
        resolve_python_modules(&files, &|_| false)
            .iter()
            .all(|m| m.imports.is_empty())
    );
    files.extend(extract(root, &[("b.py", "import a")]));
    let live = |p: &Path| p == root.join("a.py") || p == root.join("b.py");
    let findings = evaluate_graph(
        &files,
        Some(root),
        &live,
        &|_| None,
        &EntryPoints::default(),
    );
    assert!(
        findings.iter().any(|f| f.kind == FindingKind::ImportCycle),
        "{findings:?}"
    );
    let map = build_python_map_snapshot(&files, &live, &listing(root));
    assert_eq!(map.files[1].path, "b.py");
    assert_eq!(map.files[1].importers, ["a.py", "book.ipynb"]);
    assert_eq!(map.cycles, [vec!["a.py", "b.py"]]);
    let none = evaluate_graph(
        &files,
        Some(root),
        &|_| false,
        &|_| None,
        &EntryPoints::default(),
    );
    assert!(none.iter().all(|f| f.kind != FindingKind::ImportCycle));
    assert!(extract(root, &[("broken.ipynb", "{"), ("notes.md", "plain")]).is_empty());
}

#[test]
fn rust_and_mixed_js_ts_cycles_are_isolated_from_go_packages() {
    let root = Path::new("/app");
    let sources = [
        ("src/a.rs", "use crate::b;"),
        ("src/b.rs", "use crate::a;"),
        ("a.ts", "import './b.js';"),
        ("b.js", "import './a.ts';"),
        ("a/empty.go", "package a"),
        ("a/link.go", "package a\nimport \"example.org/demo/b\""),
        ("b/link.go", "package b\nimport \"example.org/demo/a\""),
    ];
    let files = extract(root, &sources);
    assert_eq!(files.len(), 7);
    let known: HashSet<PathBuf> = sources.iter().map(|(rel, _)| root.join(rel)).collect();
    let exists = |p: &Path| known.contains(p);
    let read = |p: &Path| (p == root.join("go.mod")).then(|| "module example.org/demo".to_owned());
    let findings = evaluate_graph(&files, Some(root), &exists, &read, &EntryPoints::default());
    let cycles: Vec<_> = findings
        .iter()
        .filter(|f| f.kind == FindingKind::ImportCycle)
        .collect();
    assert_eq!(cycles.len(), 3, "{findings:?}");
    for file in ["src/a.rs", "a.ts", "b.js", "a/link.go", "b/link.go"] {
        assert!(
            cycles
                .iter()
                .any(|f| f.places.iter().any(|p| p.path == file)),
            "{file}: {cycles:?}"
        );
    }
}

#[test]
fn registered_entry_points_include_workspace_members_and_exclude_surveyed_text() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "sub/pyproject.toml",
        "[project.scripts]\nlaunch = 'cli:entry'\n",
    );
    write(root, "sub/cli.py", "inside_only = 1");
    write(root, "README.md", "external_name()");
    let files = extract(root, &[("sub/cli.py", "inside_only = 1")]);
    let modules = resolve_python_modules(&files, &|_| false);
    let points = crate::graph::collect_python_entry_points(&modules, &listing(root));
    assert!(points.is_callable("cli", "entry"));
    assert!(points.is_named_outside("external_name"));
    assert!(!points.is_named_outside("inside_only"));
}

#[test]
fn rechecks_include_the_callback_and_reject_new_syntax_errors() {
    let check = ProjectRecheck::new(|_, text| {
        text.find("bad")
            .map(|at| Finding {
                rule: "project".into(),
                severity: Severity::Warning,
                range: at..at + 3,
            })
            .into_iter()
            .collect()
    });
    let path = Path::new("source.py");
    let origin = &check.findings(path, "bad()")[0];
    let verifier = Verifier::new(&check);
    assert!(
        verifier
            .verify(origin, &[(path, "bad()", Some("good()"))])
            .is_empty()
    );
    assert!(matches!(
        verifier
            .verify(origin, &[(path, "bad()", Some("bad(1)"))])
            .as_slice(),
        [Rejection::NotCleared { .. }]
    ));
    for name in ["file.py", "file.pyi", "file.ipynb"] {
        let errors = check.findings(Path::new(name), "(");
        assert_eq!(errors[0].severity, Severity::Error);
    }
    let book = Path::new("book.ipynb");
    assert!(
        check
            .findings(book, &notebook("%time 1", "x = 2"))
            .is_empty()
    );
    assert_eq!(check.findings(book, &notebook("x = (", "1)")).len(), 1);
    assert!(check.findings(Path::new("data.csv"), "(").is_empty());
}

fn issue(message: &str, severity: Severity, place: &str) -> IssueRecord {
    IssueRecord {
        key: ("app.py".into(), "pack/rule".into(), message.into()),
        severity,
        place: place.into(),
        plan_only: true,
    }
}

#[test]
fn audit_diffs_count_duplicate_fingerprints_and_preserve_wire_fields() {
    let old = [
        issue("same", Severity::Warning, "app.py:1"),
        issue("fixed", Severity::Error, "app.py:2"),
    ];
    let current = [
        issue("same", Severity::Warning, "app.py:5"),
        issue("same", Severity::Info, "app.py:9"),
    ];
    let (fresh, resolved, added) = diff_issue_records(&old, &current);
    assert_eq!((fresh, resolved), (1, 1));
    assert_eq!(added[0].place, "app.py:9");
    assert_eq!(summarize_records(&current).plan_only, 1);
    let report = build_report(&[".".into()], &current, Some(("HEAD", &old)));
    assert_eq!(
        serde_json::to_value(report).unwrap(),
        json!({
            "schema_version":1,"paths":["."],"since":"HEAD",
            "check":{"total":2,"errors":0,"warnings":1,"info":1,"hints":0,"was":2,"new":1,"resolved":1},
            "totals":{"check_issues":2,"new_check_issues":1,"resolved_check_issues":1},
            "regressions":[{"source":"check","kind":"pack/rule","place":"app.py:9","message":"same"}],
            "regression":true,"strict_clean":false,"next":null
        })
    );
    let report = build_report(&[], &old, None);
    assert_eq!(report.regressions.len(), 1);
    assert!(report.regression);
    let empty = serde_json::to_value(build_report(&[], &[], None)).unwrap();
    assert_eq!(empty["strict_clean"], true);
    assert!(empty.get("regressions").is_none());
    assert!(empty.get("since").is_none());
    assert_eq!(empty["totals"], json!({"check_issues":0}));
}

#[test]
fn codebase_map_combines_notebook_imports_pipelines_and_duplicate_leads() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let function = "def transform(frame):\n    values = frame.select('x', 'y').dropna()\n    filtered = values.filter(values['x'] > 0)\n    result = filtered.sort_values('x').reset_index(drop=True)\n    return result.to_dict(orient='records')\n";
    write(root, "a.py", function);
    write(root, "b.py", function);
    write(
        root,
        "analysis.ipynb",
        &notebook(
            "import a",
            "out = df.assign(tax=lambda x: x['net'] * .25).assign(total=lambda x: x['tax'] + x['net'])",
        ),
    );
    let map = build_codebase_map(root, &[".".into()], 3).unwrap();
    assert_eq!(map.total_files, 3);
    assert_eq!(map.files[0].importers, ["analysis.ipynb"]);
    assert_eq!(map.leads.oversized.len(), 2);
    assert_eq!(map.leads.oversized[0].path, "a.py");
    assert_eq!(map.leads.duplicates.len(), 1);
    assert_eq!(map.pipelines.len(), 1);
    assert_eq!(map.pipelines[0].source, ["net"]);
    assert_eq!(map.pipelines[0].links[0].columns, ["tax"]);
    assert_eq!(serde_json::to_value(&map).unwrap()["schema_version"], 1);
}
