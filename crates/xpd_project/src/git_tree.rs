//! Read-only snapshots of committed Git trees.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use ruff_db::system::walk_directory::WalkDirectoryBuilder;
use ruff_db::system::{
    DirectoryEntry, MemoryFileSystem, Metadata, System, SystemPath, SystemPathBuf,
    SystemVirtualPath, WhichError, WhichResult, WritableSystem,
};
use ruff_notebook::{Notebook, NotebookError};

/// The top folder of the git repository that holds `path`. `None` outside a repository.
pub fn git_repository(path: &Path) -> Option<PathBuf> {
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
pub struct Tree<'p> {
    /// The folder that the paths of the history start from. `None` outside a repository.
    pub top: Option<&'p Path>,
    /// The folder that the printed paths start from, for a snapshot. `None` prints each path as it was given.
    pub shown_from: Option<&'p Path>,
}

impl Tree<'_> {
    /// The path of the file at `path` below the top of the repository, as git writes it.
    pub fn tracked(&self, absolute: &Path) -> Option<String> {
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
    pub fn shown(&self, path: &Path) -> String {
        let below = (self.shown_from).and_then(|from| path.strip_prefix(from).ok());
        let path = below.unwrap_or(path);
        path.strip_prefix(".").unwrap_or(path).display().to_string()
    }
}

/// A commit mounted at the repository root. Clones share the immutable in-memory files.
#[derive(Clone, Debug)]
pub struct GitTreeSystem {
    files: MemoryFileSystem,
    root: SystemPathBuf,
}

impl GitTreeSystem {
    /// Reads regular blobs straight from Git. No symlink in the tree can lead to host files.
    pub fn from_commit(repo_root: &Path, rev: &str) -> Result<Self> {
        let root = fs::canonicalize(repo_root)?;
        let repo = gix::open(&root)?;
        let root = SystemPath::from_std_path(&root).context("non-UTF-8 Git repository path")?;
        let commit =
            resolve_commit(&repo, rev).with_context(|| format!("{rev} names no commit"))?;
        let files = MemoryFileSystem::new();
        files.create_directory_all(root)?;
        for entry in commit.tree()?.traverse().breadthfirst.files()? {
            if !entry.mode.is_blob() {
                continue;
            }
            let Ok(path) = std::str::from_utf8(&entry.filepath) else {
                continue;
            };
            if Path::new(path)
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
            {
                let blob = repo.find_blob(entry.oid)?;
                files.write_file_all(root.join(path), &blob.data)?;
            }
        }
        Ok(Self {
            files,
            root: root.to_path_buf(),
        })
    }
}

/// The workspace builds gix without its index-dependent revision parser. Resolve names and
/// object prefixes in the object database, then follow Git's parent and ancestor suffixes.
fn resolve_commit<'r>(repo: &'r gix::Repository, rev: &str) -> Result<gix::Commit<'r>> {
    let (name, mut suffix) = rev.split_at(rev.find(['~', '^']).unwrap_or(rev.len()));
    ensure!(!name.is_empty(), "empty revision");
    let mut commit = if matches!(name, "HEAD" | "@") {
        repo.head_commit()?
    } else if let Some(mut reference) = repo.try_find_reference(name)? {
        reference.peel_to_commit()?
    } else {
        let width = repo.object_hash().len_in_hex();
        ensure!(
            (4..=width).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid object name"
        );
        let padded = format!("{name:0<width$}").parse::<gix::ObjectId>()?;
        let prefix = gix::hash::Prefix::new(&padded, name.len())?;
        let id = repo
            .objects
            .lookup_prefix(prefix, None)?
            .context("unknown object")?
            .map_err(|()| anyhow::anyhow!("ambiguous object prefix"))?;
        repo.find_object(id)?.peel_to_commit()?
    };
    while !suffix.is_empty() {
        let (operator, rest) = suffix.split_at(1);
        let (digits, tail) = rest.split_at(rest.find(['~', '^']).unwrap_or(rest.len()));
        let count = if digits.is_empty() {
            1
        } else {
            digits.parse::<usize>()?
        };
        let (steps, parent) = if operator == "~" {
            (count, 0)
        } else if count == 0 {
            (0, 0)
        } else {
            (1, count - 1)
        };
        for _ in 0..steps {
            let id = commit
                .parent_ids()
                .nth(parent)
                .context("missing commit parent")?
                .detach();
            commit = repo.find_commit(id)?;
        }
        suffix = tail;
    }
    Ok(commit)
}

impl System for GitTreeSystem {
    fn path_metadata(&self, path: &SystemPath) -> io::Result<Metadata> {
        self.files.metadata(self.root.join(path))
    }

    fn canonicalize_path(&self, path: &SystemPath) -> io::Result<SystemPathBuf> {
        self.files.canonicalize(self.root.join(path))
    }

    fn is_same_file(&self, first: &SystemPath, second: &SystemPath) -> io::Result<bool> {
        Ok(self.canonicalize_path(first)? == self.canonicalize_path(second)?)
    }

    fn which(&self, _: &str) -> WhichResult {
        Err(WhichError::CannotFindBinaryPath)
    }

    fn read_to_string(&self, path: &SystemPath) -> io::Result<String> {
        self.files.read_to_string(self.root.join(path))
    }

    fn read_to_notebook(&self, path: &SystemPath) -> Result<Notebook, NotebookError> {
        Notebook::from_source_code(&self.read_to_string(path)?)
    }

    fn read_virtual_path_to_string(&self, _: &SystemVirtualPath) -> io::Result<String> {
        Err(io::ErrorKind::NotFound.into())
    }

    fn read_virtual_path_to_notebook(
        &self,
        path: &SystemVirtualPath,
    ) -> Result<Notebook, NotebookError> {
        Notebook::from_source_code(&self.read_virtual_path_to_string(path)?)
    }

    fn current_directory(&self) -> &SystemPath {
        &self.root
    }

    fn user_config_directory(&self) -> Option<SystemPathBuf> {
        None
    }

    fn cache_dir(&self) -> Option<SystemPathBuf> {
        None
    }

    fn read_directory<'a>(
        &'a self,
        path: &SystemPath,
    ) -> io::Result<Box<dyn Iterator<Item = io::Result<DirectoryEntry>> + 'a>> {
        Ok(Box::new(self.files.read_directory(self.root.join(path))?))
    }

    fn walk_directory(&self, path: &SystemPath) -> WalkDirectoryBuilder {
        self.files.walk_directory(self.root.join(path))
    }

    fn as_writable(&self) -> Option<&dyn WritableSystem> {
        None
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn dyn_clone(&self) -> Box<dyn System> {
        Box::new(self.clone())
    }
}
