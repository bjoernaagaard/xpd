//! Package checks: packages a library works better with, reported once per project when the
//! project's venv has the library but not the package.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use xpd_python::query::keyword_arg;
use xpd_python::{PyNode, SynField, SynKind, SyntaxView};

/// The pandas reduction calls selected by the missing-bottleneck package check.
pub fn missing_bottleneck(call: PyNode<'_>) -> bool {
    static WINDOW: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\.\s*(groupby|rolling|resample|expanding|ewm)\s*\(").unwrap()
    });
    if call.kind() != SynKind::Call {
        return false;
    }
    let Some(function) = call
        .field(SynField::Function)
        .filter(|f| f.kind() == SynKind::Attribute)
    else {
        return false;
    };
    let Some(method) = function.field(SynField::Attribute).map(PyNode::text) else {
        return false;
    };
    let reduction = |name: &str| matches!(name, "std" | "var" | "median" | "min" | "max");
    if !reduction(method) && !matches!(method, "agg" | "aggregate") {
        return false;
    }
    let Some(object) = function.field(SynField::Object) else {
        return false;
    };
    if (object.kind() == SynKind::Identifier
        && matches!(
            object.text(),
            "np" | "numpy" | "math" | "statistics" | "builtins"
        ))
        || WINDOW.is_match(object.text())
        || keyword_arg(call, "skipna").is_some_and(|value| value.kind() == SynKind::False)
    {
        return false;
    }
    reduction(method)
        || call.field(SynField::Arguments).is_some_and(|args| {
            args.dfs().any(|node| {
                node.kind() == SynKind::String
                    && node
                        .text()
                        .strip_prefix(['\'', '"'])
                        .and_then(|value| value.strip_suffix(['\'', '"']))
                        .is_some_and(reduction)
            })
        })
}

/// What the `onlyWhere` shapes of the package checks matched in the files of one run.
#[derive(Debug, Default, Clone)]
pub struct Calls(BTreeMap<(String, String), Seen>);

/// The matches of one check's `onlyWhere`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Seen {
    pub count: usize,
    /// The file and line of the first match, by path and then by line.
    pub first: (PathBuf, usize),
}

impl Seen {
    pub fn first_in(&self, project: &Path) -> String {
        let (path, line) = &self.first;
        let display = shown_path(path, project)
            .to_string_lossy()
            .replace('\\', "/");
        format!("{display}:{line}")
    }
}

impl Calls {
    pub fn find(path: &Path, project: Option<&Path>, text: &str) -> Self {
        Self::find_parsed(path, project, SyntaxView::parse(text).root(text))
    }

    pub fn find_parsed(path: &Path, project: Option<&Path>, root: PyNode<'_>) -> Self {
        let mut calls = Self::default();
        let mut lines = root
            .dfs()
            .filter(|&node| missing_bottleneck(node))
            .map(PyNode::line);
        if let Some(first) = lines.next() {
            let path = shown_path(path, project.unwrap_or_else(|| Path::new("")));
            calls.add(
                ("pandas".into(), "missing-bottleneck".into()),
                Seen {
                    count: 1 + lines.count(),
                    first: (path, first),
                },
            );
        }
        calls
    }

    /// Adds the matches of `other`, from other files of the same run.
    pub fn merge(&mut self, other: Self) {
        for (key, seen) in other.0 {
            self.add(key, seen);
        }
    }

    fn add(&mut self, key: (String, String), seen: Seen) {
        let Some(known) = self.0.get_mut(&key) else {
            self.0.insert(key, seen);
            return;
        };
        known.count += seen.count;
        if seen.first < known.first {
            known.first = seen.first;
        }
    }

    pub fn entries(&self) -> Vec<(String, String, Seen)> {
        self.0
            .iter()
            .map(|((pack, id), seen)| (pack.clone(), id.clone(), seen.clone()))
            .collect()
    }

    pub fn from_entries(entries: Vec<(String, String, Seen)>) -> Self {
        let mut calls = Self::default();
        for (pack, id, seen) in entries {
            calls.add((pack, id), seen);
        }
        calls
    }

    pub fn get(&self, pack: &str, check: &str) -> Option<&Seen> {
        self.0.get(&(pack.to_owned(), check.to_owned()))
    }
}

/// The nearest `pyproject.toml` in or above `project`, where the search for the venv also
/// starts. The venv may live elsewhere, such as in `$VIRTUAL_ENV`.
pub fn nearest_pyproject(project: &Path) -> Option<PathBuf> {
    project
        .ancestors()
        .map(|dir| dir.join("pyproject.toml"))
        .find(|path| path.is_file())
}

/// The names in the `[tool.<name>]` and `[tool.<name>.<part>]` table headers of a
/// `pyproject.toml`.
pub fn configured_tools(pyproject: &str) -> Vec<&str> {
    pyproject
        .lines()
        .filter_map(|line| line.trim().strip_prefix("[tool."))
        .filter_map(|rest| rest.split(['.', ']']).next())
        .collect()
}

/// `path` relative to `project` when it is inside it, without a leading `./`, matching how
/// tracked files are formatted across live and snapshot trees.
pub fn shown_path(path: &Path, project: &Path) -> PathBuf {
    let relative = if let Ok(stripped) = path.strip_prefix(project) {
        stripped.to_path_buf()
    } else if path.is_absolute()
        && let (Ok(real_path), Ok(real_project)) =
            (fs::canonicalize(path), fs::canonicalize(project))
        && let Ok(stripped) = real_path.strip_prefix(&real_project)
    {
        stripped.to_path_buf()
    } else {
        path.to_path_buf()
    };
    relative
        .strip_prefix(".")
        .unwrap_or(&relative)
        .to_path_buf()
}
