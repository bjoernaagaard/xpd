//! Repository filesystem walking, git-root discovery, finding locations, and git object reading.

pub(crate) mod gix_source;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use ast_grep_core::Language;
use ast_grep_language::SupportLang;
use serde::{Deserialize, Serialize};

use crate::git;

/// One place of a finding. Lines count from 1.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct FindingPlace {
    pub(crate) path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) end_line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) column: Option<usize>,
}

impl FindingPlace {
    /// Creates a file-level finding location with no line number.
    pub(crate) fn file(path: &str) -> Self {
        Self {
            path: path.to_owned(),
            line: None,
            end_line: None,
            column: None,
        }
    }

    /// Creates a 1-indexed line finding location.
    pub(crate) fn line(path: &str, line: usize) -> Self {
        Self {
            line: Some(line),
            ..Self::file(path)
        }
    }

    /// Formats this location as `path`, `path:line`, or `path:line-end`.
    pub(crate) fn text(&self) -> String {
        match (self.line, self.end_line) {
            (Some(line), Some(end)) => format!("{}:{line}-{end}", self.path),
            (Some(line), None) => format!("{}:{line}", self.path),
            _ => self.path.clone(),
        }
    }
}

/// A read-only view of a repository: the files in a commit or in the working tree, and their
/// bytes. The git backend implements this over the object database directly without checking
/// files out to disk, and without assuming anything about the object format of the repository.
pub(crate) trait ContentSource: std::fmt::Debug + Send + Sync {
    /// The code files under `paths` at `commit`, or in the working tree when it is `None`,
    /// each as its path, the id of its blob and its language.
    fn list_code_files(
        &self,
        paths: &[PathBuf],
        commit: Option<&str>,
    ) -> Result<Vec<(String, String, SupportLang)>>;

    /// The text of the blob `blob_oid`, which is the file at `rel_path`.
    fn read_blob(&self, rel_path: &str, blob_oid: &str) -> Result<Arc<str>>;
}

/// The top folder of the git repository that holds `path`. `None` outside a repository.
pub(crate) fn git_repository(path: &Path) -> Option<PathBuf> {
    let folder = if path.is_dir() {
        path
    } else {
        path.parent()
            .filter(|folder| !folder.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
    };
    let top = git::output(folder, &["rev-parse", "--show-toplevel"]).ok()?;
    fs::canonicalize(top.trim_end_matches(['\r', '\n'])).ok()
}

/// The folders that the files of a survey are in.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Tree<'p> {
    /// The folder that the paths of the history start from. `None` outside a repository.
    pub(crate) top: Option<&'p Path>,
    /// The folder that the printed paths start from, for the copy of a commit, whose files are
    /// in a temporary folder. `None` prints each path as it was given.
    pub(crate) shown_from: Option<&'p Path>,
}

impl Tree<'_> {
    /// The path of the file at `path` below the top of the repository, as git writes it.
    pub(crate) fn tracked(&self, absolute: &Path) -> Option<String> {
        self.top
            .and_then(|top| absolute.strip_prefix(top).ok())
            .map(|below| below.to_string_lossy().replace('\\', "/"))
    }

    /// The path as the ledger prints it, without the `./` of a walk that starts in this folder.
    pub(crate) fn shown(&self, path: &Path) -> String {
        let below = (self.shown_from).and_then(|from| path.strip_prefix(from).ok());
        let path = below.unwrap_or(path);
        path.strip_prefix(".").unwrap_or(path).display().to_string()
    }
}

/// A language whose files hold code. A data, markup, or Python type-stub (`.pyi`) file repeats
/// its structure by nature and carries no runtime code, so its copies and changes say nothing
/// about the design.
pub(crate) fn code(path: &Path) -> Option<SupportLang> {
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pyi"))
    {
        return None;
    }
    SupportLang::from_path(path).filter(|language| {
        !matches!(
            language,
            SupportLang::Json
                | SupportLang::Yaml
                | SupportLang::Html
                | SupportLang::Css
                | SupportLang::Markdown
        )
    })
}

/// The files of code under `paths`, in path order. A folder that cannot be read is named on
/// stderr, and the rest of the project is still read.
pub(crate) fn walk_code_files(paths: &[PathBuf]) -> Vec<(PathBuf, SupportLang)> {
    let Some((first, rest)) = paths.split_first() else {
        return Vec::new();
    };
    let mut walk = ignore::WalkBuilder::new(first);
    for path in rest {
        walk.add(path);
    }
    let mut files = Vec::new();
    for entry in walk.build() {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                eprintln!("xpd: {error}");
                continue;
            }
        };
        if entry.file_type().is_some_and(|kind| kind.is_file())
            && let Some(language) = code(entry.path())
        {
            files.push((entry.into_path(), language));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files.dedup_by(|a, b| a.0 == b.0);
    files
}
