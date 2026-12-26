//! Repository filesystem walking, git-root discovery, and finding locations.

pub(crate) mod gix_source;

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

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
    let repo = gix::discover_with_environment_overrides(folder).ok()?;
    fs::canonicalize(repo.workdir()?).ok()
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
        let top = self.top?;
        let below = absolute
            .strip_prefix(top)
            .ok()
            .map(Path::to_path_buf)
            .or_else(|| {
                absolute
                    .is_absolute()
                    .then(|| fs::canonicalize(absolute).ok())
                    .flatten()
                    .and_then(|canonical| canonical.strip_prefix(top).ok().map(Path::to_path_buf))
            })?;
        Some(below.to_string_lossy().replace('\\', "/"))
    }

    /// The path as the ledger prints it, without the `./` of a walk that starts in this folder.
    pub(crate) fn shown(&self, path: &Path) -> String {
        let below = (self.shown_from).and_then(|from| path.strip_prefix(from).ok());
        let path = below.unwrap_or(path);
        path.strip_prefix(".").unwrap_or(path).display().to_string()
    }
}
