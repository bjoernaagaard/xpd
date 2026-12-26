//! The files on disk that a survey of the ledger reads.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, RwLock};

use rayon::prelude::*;

use crate::repo_tree::Tree;

/// The code files that one survey reads, and where their text comes from.
#[derive(Debug)]
pub(crate) struct Listing {
    top: Option<PathBuf>,
    roots: Vec<PathBuf>,
    dir_entries: DirEntriesCache,
}

type DirEntriesCache = RwLock<HashMap<PathBuf, Option<HashSet<OsString>>>>;

impl Listing {
    /// The files under `paths`, which are in the folders of `tree`. `top` is the top of the
    /// repository.
    pub(crate) fn of(paths: &[PathBuf], tree: Tree<'_>, top: Option<&Path>) -> Self {
        Self {
            top: top.map(Path::to_path_buf),
            roots: collect_disk_roots(paths, tree, top),
            dir_entries: RwLock::new(HashMap::new()),
        }
    }

    /// Whether a regular file exists at `path`, matching on-disk
    /// directory entries case-sensitively so case-insensitive filesystems do not alias names.
    pub(crate) fn exists(&self, path: &Path) -> bool {
        disk_file_exists_exact(path, &self.roots, &self.dir_entries)
    }

    /// The path below the repository top and the text of every UTF-8 file of the repository
    /// that `wanted` keeps. A file larger than 2 MB, a hidden
    /// file and a file that git ignores are left out, and so is every file outside a
    /// repository.
    pub(crate) fn repo_texts(&self, wanted: impl Fn(&Path) -> bool) -> Vec<(String, String)> {
        const LARGEST: usize = 2 * 1024 * 1024;
        let Some(top) = self.top.as_deref() else {
            return Vec::new();
        };
        (walked_repo_files(top).into_iter())
            .filter(|path| wanted(path))
            .collect::<Vec<_>>()
            .into_par_iter()
            .filter(|path| {
                (fs::metadata(path))
                    .is_ok_and(|data| usize::try_from(data.len()).is_ok_and(|size| size <= LARGEST))
            })
            .filter_map(|path| {
                let below = path.strip_prefix(top).ok()?.to_str()?.to_owned();
                Some((below, fs::read_to_string(&path).ok()?))
            })
            .collect()
    }

    /// Reads a UTF-8 file at `rel_path` below the repository top.
    pub(crate) fn repo_file(&self, rel_path: &str) -> Option<String> {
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
    crate::imports::exact_leaf_entry(path, |dir, name| dir_contains_exact(dir, name, dir_entries))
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

/// The files under each repository top that this process walked, so that the surveys of one
/// run that read files outside their paths walk the repository once.
static WALKED: Mutex<Vec<(PathBuf, Vec<PathBuf>)>> = Mutex::new(Vec::new());

/// The regular files below `top` that the walk keeps (no hidden entries, nothing that
/// `.gitignore` or `.ignore` leaves out), walked once per process.
pub(crate) fn walked_repo_files(top: &Path) -> Vec<PathBuf> {
    if let Ok(walked) = WALKED.lock()
        && let Some((_, files)) = walked.iter().find(|(seen, _)| seen == top)
    {
        return files.clone();
    }
    let mut walk = ignore::WalkBuilder::new(top);
    walk.filter_entry(crate::source::is_not_venv_dir);
    let files: Vec<PathBuf> = (walk.build().flatten())
        .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
        .map(ignore::DirEntry::into_path)
        .collect();
    if let Ok(mut walked) = WALKED.lock() {
        walked.push((top.to_path_buf(), files.clone()));
    }
    files
}
