use std::fs;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use crate::fix_spec::FixPlanKind;
use crate::report::Issue;
use crate::service::Session;

const UNUSED_DEPENDENCY_PYPROJECT: &str = "[project]
name = \"demo\"
version = \"0.1.0\"
dependencies = [
  \"numpy>=2\",
  \"httpx>=0.29\",
  \"scikit-learn>=1.5\",
  \"pytest-thing>=1\",
  \"ghost>=1\",
  \"plugin-pkg>=1\",
  \"plotly>=6\",
  \"pandas>=2\",
]

[project.optional-dependencies]
fast = [\"polars>=1\"]
slow = [\"orjson>=3\"]
";

const UNUSED_DEPENDENCY_FILES: &[(&str, &str)] = &[
    ("pkg/__init__.py", ""),
    (
        "pkg/core.py",
        "import numpy as np\nimport pandas as pd\nimport polars as pl\nfrom sklearn.linear_model import Ridge\n\nMODELS = (np, pd, pl, Ridge)\n",
    ),
    ("pkg/plugins.py", "PLUGIN = \"plugin_pkg.loader\"\n"),
    (
        "tests/test_core.py",
        "import pytest_thing\n\n\ndef test_core() -> None:\n    assert pytest_thing\n",
    ),
];

/// Installed distributions as `(dist-info folder, file name, contents)`. `ghost` is absent.
const UNUSED_DEPENDENCY_VENV: &[(&str, &str, &str)] = &[
    ("numpy-2.5.5.dist-info", "top_level.txt", "numpy\n"),
    ("httpx-0.29.0.dist-info", "RECORD", "httpx/__init__.py,,\n"),
    (
        "scikit_learn-1.10.0.dist-info",
        "RECORD",
        "sklearn/__init__.py,,\nscikit_learn.libs/libgomp.so,,\n",
    ),
    (
        "pytest_thing-1.0.0.dist-info",
        "top_level.txt",
        "pytest_thing\n",
    ),
    (
        "plugin_pkg-1.0.0.dist-info",
        "top_level.txt",
        "plugin_pkg\n",
    ),
    (
        "plotly-7.1.0.dist-info",
        "top_level.txt",
        "plotly\n_plotly_utils\n",
    ),
    ("pandas-3.1.2.dist-info", "RECORD", "pandas/__init__.py,,\n"),
    (
        "matplotlib-3.11.0.dist-info",
        "top_level.txt",
        "matplotlib\n",
    ),
    ("polars-2.2.0.dist-info", "top_level.txt", "polars\n"),
    (
        "orjson-3.11.0.dist-info",
        "RECORD",
        "orjson/__init__.py,,\nTHIRD_PARTY_NOTICES.html,,\n",
    ),
];

fn write_files(root: &Path, files: &[(&str, &str)]) {
    for &(rel, content) in files {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent directories");
        }
        fs::write(&path, content).expect("write fixture file");
    }
}

fn unused_dependency_issues(issues: &[Issue]) -> Vec<&Issue> {
    issues
        .iter()
        .filter(|issue| issue.id.package() == "untangle" && issue.id.name() == "unused-dependency")
        .collect()
}

fn rule_hits(issues: &[Issue]) -> Vec<(String, usize)> {
    let mut hits: Vec<(String, usize)> = unused_dependency_issues(issues)
        .into_iter()
        .map(|issue| {
            let file = issue
                .file
                .to_string_lossy()
                .replace('\\', "/")
                .trim_start_matches("./")
                .to_owned();
            let line = issue.position.map_or(0, |pos| pos.line);
            (file, line)
        })
        .collect();
    hits.sort();
    hits
}

#[test]
fn unused_dependency_boundary_table() {
    let dir = TempDir::new().expect("create temp workspace");
    fs::write(
        dir.path().join("pyproject.toml"),
        UNUSED_DEPENDENCY_PYPROJECT,
    )
    .expect("write pyproject.toml");
    write_files(dir.path(), UNUSED_DEPENDENCY_FILES);
    let site = dir.path().join(".venv/lib/python3.13/site-packages");
    for &(dist_info, name, contents) in UNUSED_DEPENDENCY_VENV {
        let folder = site.join(dist_info);
        fs::create_dir_all(&folder).expect("create dist-info folder");
        fs::write(folder.join(name), contents).expect("write dist-info file");
    }
    let installed = crate::venv::Venv::find_from(dir.path())
        .unwrap()
        .distributions();
    let plugin: crate::venv::EntryPoints = installed.entry_points_of("pytest-thing").unwrap();
    assert!(!plugin.plugin);
    let expected = vec![
        ("pyproject.toml".to_owned(), 6),
        ("pyproject.toml".to_owned(), 8),
        ("pyproject.toml".to_owned(), 17),
    ];

    let session = Session::with_rules(
        dir.path().to_path_buf(),
        None,
        vec!["untangle/unused-dependency".to_owned()],
    );
    let checked = session
        .check(&[PathBuf::from(".")])
        .expect("check full workspace");
    let hits = rule_hits(&checked.report.issues);
    assert_eq!(
        hits, expected,
        "unused-dependency boundary table mismatch: expected httpx (unused), pytest-thing \
         (tests only) and the orjson extra only, got {hits:?}"
    );
    let plans: Vec<Option<FixPlanKind>> = unused_dependency_issues(&checked.report.issues)
        .into_iter()
        .map(|issue| issue.fix_plan)
        .collect();
    assert!(
        plans
            .iter()
            .all(|plan| *plan == Some(FixPlanKind::RemoveProjectDependency)),
        "unused-dependency boundary table mismatch: every finding needs a \
         remove-project-dependency plan, got {plans:?}"
    );

    let narrowed = session
        .check(&[PathBuf::from("pkg/plugins.py")])
        .expect("check narrowed single file");
    let narrowed_hits = rule_hits(&narrowed.report.issues);
    assert_eq!(
        narrowed_hits, expected,
        "unused-dependency boundary table mismatch: the used set must cover the whole project \
         when checking one file, got {narrowed_hits:?}"
    );

    fs::remove_dir_all(dir.path().join(".venv")).expect("remove venv");
    let silent = Session::with_rules(
        dir.path().to_path_buf(),
        None,
        vec!["untangle/unused-dependency".to_owned()],
    )
    .with_venv(None, dir.path().to_path_buf())
    .check(&[PathBuf::from(".")])
    .expect("check workspace without venv");
    let silent_hits = rule_hits(&silent.report.issues);
    assert!(
        silent_hits.is_empty(),
        "unused-dependency boundary table mismatch: without a venv the rule must stay silent, \
         got {silent_hits:?}"
    );
}
