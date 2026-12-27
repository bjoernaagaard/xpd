//! Repository walks and case-sensitive file lookup for one workspace snapshot.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use anyhow::{Context, Result};
use rayon::prelude::*;

use crate::git_tree::Tree;

/// The code files that one survey reads, and where their text comes from.
#[derive(Debug)]
pub struct Listing {
    top: Option<PathBuf>,
    roots: Vec<PathBuf>,
    dir_entries: DirEntriesCache,
    files: OnceLock<Vec<PathBuf>>,
}

type DirEntriesCache = RwLock<HashMap<PathBuf, Option<HashSet<OsString>>>>;

impl Listing {
    /// The files under `paths`, which are in the folders of `tree`. `top` is the top of the
    /// repository.
    pub fn of(paths: &[PathBuf], tree: Tree<'_>, top: Option<&Path>) -> Self {
        Self {
            top: top.map(Path::to_path_buf),
            roots: collect_disk_roots(paths, tree, top),
            files: OnceLock::new(),
            dir_entries: RwLock::new(HashMap::new()),
        }
    }

    /// Whether a regular file exists at `path`, matching on-disk
    /// directory entries case-sensitively so case-insensitive filesystems do not alias names.
    pub fn exists(&self, path: &Path) -> bool {
        disk_file_exists_exact(path, &self.roots, &self.dir_entries)
    }

    /// The path below the repository top and the text of every UTF-8 file of the repository
    /// that `wanted` keeps. A file larger than 2 MB, a hidden
    /// file and a file that git ignores are left out, and so is every file outside a
    /// repository.
    pub fn repo_texts(&self, wanted: impl Fn(&Path) -> bool) -> Vec<(String, String)> {
        const LARGEST: usize = 2 * 1024 * 1024;
        let Some(top) = self.top.as_deref() else {
            return Vec::new();
        };
        self.files
            .get_or_init(|| walked_repo_files(top))
            .iter()
            .filter(|path| wanted(path))
            .collect::<Vec<_>>()
            .into_par_iter()
            .filter(|path| {
                (fs::metadata(path))
                    .is_ok_and(|data| usize::try_from(data.len()).is_ok_and(|size| size <= LARGEST))
            })
            .filter_map(|path| {
                let below = path.strip_prefix(top).ok()?.to_str()?.replace('\\', "/");
                Some((below, fs::read_to_string(path).ok()?))
            })
            .collect()
    }

    /// Reads a UTF-8 file at `rel_path` below the repository top.
    pub fn repo_file(&self, rel_path: &str) -> Option<String> {
        let root = self.top.as_deref().unwrap_or_else(|| Path::new("."));
        fs::read_to_string(root.join(rel_path)).ok()
    }
}

fn collect_disk_roots(paths: &[PathBuf], tree: Tree<'_>, top: Option<&Path>) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for candidate in [top, tree.top, tree.shown_from]
        .into_iter()
        .flatten()
        .chain(paths.iter().map(PathBuf::as_path))
    {
        let dir = if candidate.is_dir() {
            candidate
        } else if let Some(parent) = candidate.parent() {
            parent
        } else {
            continue;
        };
        if !dir.as_os_str().is_empty() && !roots.iter().any(|existing| existing == dir) {
            roots.push(dir.to_path_buf());
        }
        if let Ok(canon) = fs::canonicalize(dir)
            && !roots.contains(&canon)
        {
            roots.push(canon);
        }
    }
    roots
}

fn disk_file_exists_exact(path: &Path, roots: &[PathBuf], dir_entries: &DirEntriesCache) -> bool {
    if !path.is_file() {
        return false;
    }
    if let Some((base, rel)) = roots
        .iter()
        .filter_map(|root| {
            path.strip_prefix(root)
                .ok()
                .map(|rel| (root.as_path(), rel))
        })
        .max_by_key(|(root, _)| root.components().count())
    {
        return exact_relative_components(base, rel, dir_entries);
    }
    exact_leaf_entry(path, |dir, name| dir_contains_exact(dir, name, dir_entries))
}

fn exact_relative_components(base: &Path, rel: &Path, dir_entries: &DirEntriesCache) -> bool {
    let mut dir = base.to_path_buf();
    for component in rel.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(name) => {
                if !dir_contains_exact(&dir, name, dir_entries) {
                    return false;
                }
                dir.push(name);
            }
            Component::ParentDir => {
                if !dir.pop() {
                    return false;
                }
            }
            Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    true
}

fn dir_contains_exact(dir: &Path, name: &OsStr, dir_entries: &DirEntriesCache) -> bool {
    if let Ok(guard) = dir_entries.read()
        && let Some(cached) = guard.get(dir)
    {
        return cached.as_ref().is_none_or(|names| names.contains(name));
    }
    let loaded = fs::read_dir(dir).ok().map(|entries| {
        entries
            .flatten()
            .map(|entry| entry.file_name())
            .collect::<HashSet<OsString>>()
    });
    let present = loaded.as_ref().is_none_or(|names| names.contains(name));
    if let Ok(mut guard) = dir_entries.write() {
        guard.entry(dir.to_path_buf()).or_insert(loaded);
    }
    present
}

/// Visible regular files outside ignored folders and virtual environments.
pub fn walked_repo_files(top: &Path) -> Vec<PathBuf> {
    let mut walk = ignore::WalkBuilder::new(top);
    walk.filter_entry(is_not_venv_dir);
    walk.build()
        .flatten()
        .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
        .map(ignore::DirEntry::into_path)
        .collect()
}

/// Whether `path` has the `.py` extension.
pub fn is_python(path: &Path) -> bool {
    path.extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("py"))
}

pub fn is_notebook(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ipynb"))
}

pub fn is_python_or_notebook(path: &Path) -> bool {
    is_python(path) || is_notebook(path)
}

fn cannot_read(path: &Path) -> String {
    format!("cannot read {}", path.display())
}

/// Whether `entry` is outside a Python virtual environment (directories carrying `pyvenv.cfg`).
pub fn is_not_venv_dir(entry: &ignore::DirEntry) -> bool {
    !(entry.file_type().is_some_and(|t| t.is_dir()) && entry.path().join("pyvenv.cfg").is_file())
}

/// The files under `paths` that `wanted` keeps, each once. A path that is a file is always
/// taken.
pub fn files_under(
    root: &Path,
    paths: &[PathBuf],
    wanted: impl Fn(&Path) -> bool,
) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |path: &Path, disk: &Path| -> Result<()> {
        let real = fs::canonicalize(disk).with_context(|| cannot_read(path))?;
        if seen.insert(real) {
            files.push(path.to_path_buf());
        }
        Ok(())
    };
    for p in paths {
        let disk = root.join(p);
        let meta = fs::metadata(&disk).with_context(|| cannot_read(p))?;
        if meta.is_file() {
            add(p, &disk)?;
            continue;
        }
        let mut walk = ignore::WalkBuilder::new(&disk);
        walk.filter_entry(is_not_venv_dir);
        for entry in walk.build() {
            let entry = entry.with_context(|| cannot_read(p))?;
            if entry.file_type().is_some_and(|t| t.is_file()) && wanted(entry.path()) {
                let tail = entry.path().strip_prefix(&disk).unwrap_or(entry.path());
                add(&p.join(tail), entry.path())?;
            }
        }
    }
    Ok(files)
}

fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

/// Checks that `path`'s file name (and parent package folder for `__init__.py`) matches exact
/// directory entries reported by `dir_contains`.
pub fn exact_leaf_entry(path: &Path, mut dir_contains: impl FnMut(&Path, &OsStr) -> bool) -> bool {
    let Some(file_name) = path.file_name() else {
        return true;
    };
    let parent = parent_dir(path);
    if !dir_contains(parent, file_name) {
        return false;
    }
    if file_name == OsStr::new("__init__.py")
        && let Some(pkg_name) = parent.file_name()
    {
        return dir_contains(parent_dir(parent), pkg_name);
    }
    true
}
