//! The files that a survey of the ledger reads: the files of today on disk, or the files of a
//! commit, which `GixSource` reads from the git object database without writing them anywhere.
//!
//! The files of a commit are listed the way `ledger::files` lists them in a copy of the commit
//! that has no git folder: regular files of code below each path, without hidden entries and
//! without what `.ignore` files leave out, sorted and without repeats. A path that names a file
//! is kept as it is, as the walk keeps a file it is given.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, RwLock};

use rayon::prelude::*;

use anyhow::Result;

use crate::repo_tree::Tree;

/// The code files that one survey reads, and where their text comes from.
#[derive(Debug)]
pub(crate) struct Listing {
    origin: Origin,
}

type DirEntriesCache = RwLock<HashMap<PathBuf, Option<HashSet<OsString>>>>;

#[derive(Debug)]
enum Origin {
    Disk {
        top: Option<PathBuf>,
        roots: Vec<PathBuf>,
        dir_entries: DirEntriesCache,
    },
    /// The files of a commit, each stored by its path in the copy of the commit.
    Commit {
        source: GixSource,
        commit: String,
        copy: PathBuf,
        blobs: HashSet<PathBuf>,
    },
}

impl Listing {
    /// The files under `paths`, which are in the folders of `tree`. `top` is the top of the
    /// repository and `commit` the commit the files are from, which is `HEAD` for the files of
    /// today. The files of another commit are read from the object database of `top`.
    pub(crate) fn of(
        paths: &[PathBuf],
        tree: Tree<'_>,
        top: Option<&Path>,
        commit: &str,
    ) -> Result<Self> {
        if commit != "HEAD"
            && let (Some(top), Some(copy)) = (top, tree.top)
        {
            return Self::at_commit(paths, copy, top, commit);
        }
        Ok(Self {
            origin: Origin::Disk {
                top: top.map(Path::to_path_buf),
                roots: collect_disk_roots(paths, tree, top),
                dir_entries: RwLock::new(HashMap::new()),
            },
        })
    }

    /// The files of `commit` under `paths`, which are in `copy`, the folder that stands for the
    /// top of the repository at `top`.
    fn at_commit(paths: &[PathBuf], copy: &Path, top: &Path, commit: &str) -> Result<Self> {
        use crate::repo_tree::ContentSource as _;

        let source = GixSource::open(top);
        let roots: Vec<PathBuf> = (paths.iter())
            .filter_map(|path| path.strip_prefix(copy).ok().map(Path::to_path_buf))
            .collect();
        let mut blobs = HashSet::new();
        for (below, _blob, _language) in source.list_code_files(&roots, Some(commit))? {
            blobs.insert(copy.join(&below));
        }
        Ok(Self {
            origin: Origin::Commit {
                source,
                commit: commit.to_owned(),
                copy: copy.to_path_buf(),
                blobs,
            },
        })
    }

    /// Reads a file outside the selected paths from the surveyed tree or commit.
    pub(crate) fn text_at_absolute_path(&self, path: &Path) -> Option<String> {
        match &self.origin {
            Origin::Disk { .. } => fs::read_to_string(path).ok(),
            Origin::Commit {
                source,
                commit,
                copy,
                ..
            } => {
                let relative = path.strip_prefix(copy).ok()?.to_str()?;
                source.read_file_at(commit, relative)
            }
        }
    }

    /// Whether a regular file exists at `path` in the surveyed tree or commit, matching on-disk
    /// directory entries case-sensitively so case-insensitive filesystems do not alias names.
    pub(crate) fn exists(&self, path: &Path) -> bool {
        match &self.origin {
            Origin::Disk {
                roots, dir_entries, ..
            } => disk_file_exists_exact(path, roots, dir_entries),
            Origin::Commit {
                source,
                commit,
                copy,
                blobs,
            } => {
                if blobs.contains(path) {
                    return true;
                }
                let Ok(below) = path.strip_prefix(copy) else {
                    return false;
                };
                source.has_file_at(commit, below)
            }
        }
    }

    /// The path below the repository top and the text of every UTF-8 file of the repository
    /// that `wanted` keeps, from disk or the surveyed commit. A file larger than 2 MB, a hidden
    /// file and a file that git ignores are left out, and so is every file outside a
    /// repository.
    pub(crate) fn repo_texts(&self, wanted: impl Fn(&Path) -> bool) -> Vec<(String, String)> {
        const LARGEST: usize = 2 * 1024 * 1024;
        match &self.origin {
            Origin::Disk { top: None, .. } => Vec::new(),
            Origin::Disk { top: Some(top), .. } => (walked_repo_files(top).into_iter())
                .filter(|path| wanted(path))
                .collect::<Vec<_>>()
                .into_par_iter()
                .filter(|path| {
                    (fs::metadata(path)).is_ok_and(|data| {
                        usize::try_from(data.len()).is_ok_and(|size| size <= LARGEST)
                    })
                })
                .filter_map(|path| {
                    let below = path.strip_prefix(top).ok()?.to_str()?.to_owned();
                    Some((below, fs::read_to_string(&path).ok()?))
                })
                .collect(),
            Origin::Commit { source, commit, .. } => source
                .texts_at(commit, &wanted, LARGEST)
                .unwrap_or_default(),
        }
    }

    /// Reads a UTF-8 file at `rel_path` below the repository top, from disk or the surveyed commit.
    pub(crate) fn repo_file(&self, rel_path: &str) -> Option<String> {
        match &self.origin {
            Origin::Disk { top, .. } => {
                let root = top.as_deref().unwrap_or_else(|| Path::new("."));
                fs::read_to_string(root.join(rel_path)).ok()
            }
            Origin::Commit { source, commit, .. } => source.read_file_at(commit, rel_path),
        }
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

pub(crate) use commit::GixSource;

mod commit {
    use std::cell::RefCell;
    use std::collections::{BTreeMap, HashMap};
    use std::path::{Path, PathBuf};

    use anyhow::{Context as _, Result, bail};
    use ast_grep_language::SupportLang;
    use gix::ObjectId;
    use gix::objs::tree::EntryKind;
    use ignore::Match;
    use ignore::gitignore::{Gitignore, GitignoreBuilder};

    use crate::repo_tree::{ContentSource, code};

    /// The name of the files whose patterns leave files out of the walk.
    const IGNORE: &str = ".ignore";

    thread_local! {
        /// The repository that this thread opened last, by the folder it was opened at. A
        /// `gix::Repository` without the `parallel` feature of gix cannot move to another
        /// thread, so each thread of a survey opens its own.
        static OPENED: RefCell<Option<(PathBuf, gix::Repository)>> = const { RefCell::new(None) };
    }

    /// The files of the commits of the repository at `top`, read from its object database.
    #[derive(Debug, Clone)]
    pub(crate) struct GixSource {
        top: PathBuf,
    }

    impl GixSource {
        /// The source of the repository whose top folder is `top`. It is opened on first use.
        pub(crate) fn open(top: &Path) -> Self {
            Self {
                top: top.to_path_buf(),
            }
        }

        /// Runs `read` on this thread's handle of the repository.
        fn with<T>(&self, read: impl FnOnce(&gix::Repository) -> Result<T>) -> Result<T> {
            OPENED.with(|opened| {
                let mut opened = opened.borrow_mut();
                if opened.as_ref().is_none_or(|(top, _)| *top != self.top) {
                    let repo = gix::open(&self.top).with_context(|| {
                        format!("cannot open the repository at {}", self.top.display())
                    })?;
                    *opened = Some((self.top.clone(), repo));
                }
                let (_, repo) = opened.as_ref().context("the repository was just opened")?;
                read(repo)
            })
        }

        /// Whether a regular file exists at `rel_path` in `commit`.
        pub(super) fn has_file_at(&self, commit: &str, rel_path: &Path) -> bool {
            let rel = below_top(rel_path);
            if rel.is_empty() {
                return false;
            }
            self.with(|repo| {
                let id = ObjectId::from_hex(commit.as_bytes())?;
                let tree = repo.find_commit(id)?.tree()?;
                let Some(entry) = tree.lookup_entry_by_path(&rel)? else {
                    return Ok(false);
                };
                Ok(regular(entry.mode().kind()))
            })
            .unwrap_or(false)
        }

        /// Reads the UTF-8 regular file at `rel_path` in `commit`, if present.
        pub(super) fn read_file_at(&self, commit: &str, rel_path: &str) -> Option<String> {
            self.with(|repo| {
                let id = ObjectId::from_hex(commit.as_bytes())?;
                let tree = repo.find_commit(id)?.tree()?;
                let Some(entry) = tree.lookup_entry_by_path(rel_path)? else {
                    return Ok(None);
                };
                if !regular(entry.mode().kind()) {
                    return Ok(None);
                }
                let blob = entry.object()?.into_blob();
                Ok(std::str::from_utf8(&blob.data).ok().map(str::to_owned))
            })
            .ok()
            .flatten()
        }
    }

    /// A file of a commit: the id of its blob and what kind of entry it is.
    impl GixSource {
        /// The path and the text of each regular UTF-8 file of `commit` that `wanted` keeps
        /// and that is no larger than `largest` bytes. A hidden file or folder is left out.
        pub(super) fn texts_at(
            &self,
            commit: &str,
            wanted: &dyn Fn(&Path) -> bool,
            largest: usize,
        ) -> Result<Vec<(String, String)>> {
            self.with(|repo| {
                let id = ObjectId::from_hex(commit.as_bytes())
                    .with_context(|| format!("{commit} is not the full id of a commit"))?;
                let tree = repo.find_commit(id)?.tree()?;
                let mut texts = Vec::new();
                for entry in tree.traverse().breadthfirst.files()? {
                    let path = entry.filepath.to_string();
                    let hidden = path.split('/').any(|part| part.starts_with('.'));
                    if hidden || !regular(entry.mode.kind()) || !wanted(Path::new(&path)) {
                        continue;
                    }
                    let blob = repo.find_blob(entry.oid)?;
                    if blob.data.len() <= largest
                        && let Ok(text) = std::str::from_utf8(&blob.data)
                    {
                        texts.push((path, text.to_owned()));
                    }
                }
                Ok(texts)
            })
        }
    }

    type Entries = BTreeMap<String, (ObjectId, EntryKind)>;

    impl ContentSource for GixSource {
        fn list_code_files(
            &self,
            paths: &[PathBuf],
            commit: Option<&str>,
        ) -> Result<Vec<(String, String, SupportLang)>> {
            let Some(commit) = commit else {
                bail!("the files of the working tree are on disk, which GixSource does not read");
            };
            let entries: Entries = self.with(|repo| {
                let id = ObjectId::from_hex(commit.as_bytes())
                    .with_context(|| format!("{commit} is not the full id of a commit"))?;
                let tree = repo.find_commit(id)?.tree()?;
                Ok((tree.traverse().breadthfirst.files()?.into_iter())
                    .filter(|entry| !entry.mode.is_tree())
                    .map(|entry| (entry.filepath.to_string(), (entry.oid, entry.mode.kind())))
                    .collect())
            })?;
            let ignores = self.with(|repo| ignores(repo, &entries))?;
            let mut files = Vec::new();
            for root in paths {
                let root = below_top(root);
                if let Some(&(oid, kind)) = entries.get(&root) {
                    if regular(kind)
                        && let Some(language) = code(Path::new(&root))
                    {
                        files.push((root, oid.to_hex().to_string(), language));
                    }
                    continue;
                }
                let prefix = if root.is_empty() {
                    String::new()
                } else {
                    format!("{root}/")
                };
                let walked = (entries.range(prefix.clone()..))
                    .take_while(|(path, _)| path.starts_with(&prefix))
                    .filter(|(path, (_, kind))| regular(*kind) && walked(&ignores, &root, path));
                for (path, (oid, _)) in walked {
                    if let Some(language) = code(Path::new(path)) {
                        files.push((path.clone(), oid.to_hex().to_string(), language));
                    }
                }
            }
            files.sort_by(|a, b| Path::new(&a.0).cmp(Path::new(&b.0)));
            files.dedup_by(|a, b| a.0 == b.0);
            Ok(files)
        }
    }

    /// The path of `root` below the top of the repository, as git writes it. The top itself
    /// is the empty path.
    fn below_top(root: &Path) -> String {
        let parts: Vec<String> = (root.components())
            .filter(|part| !matches!(part, std::path::Component::CurDir))
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .collect();
        parts.join("/")
    }

    /// Whether an entry is a file that a checkout writes as a regular file.
    fn regular(kind: EntryKind) -> bool {
        matches!(kind, EntryKind::Blob | EntryKind::BlobExecutable)
    }

    /// The patterns of each `.ignore` file of the commit, by the folder that holds it, which is
    /// the empty path at the top.
    fn ignores(repo: &gix::Repository, entries: &Entries) -> Result<HashMap<String, Gitignore>> {
        let mut ignores = HashMap::new();
        for (path, &(oid, kind)) in entries {
            let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
            if name != IGNORE || !regular(kind) {
                continue;
            }
            let blob = repo.find_blob(oid)?;
            let mut builder = GitignoreBuilder::new(Path::new(folder));
            for (nth, line) in String::from_utf8_lossy(&blob.data).lines().enumerate() {
                let line = if nth == 0 {
                    line.trim_start_matches('\u{feff}')
                } else {
                    line
                };
                let _ = builder.add_line(None, line);
            }
            ignores.insert(folder.to_owned(), builder.build()?);
        }
        Ok(ignores)
    }

    /// Whether the walk from `root` reaches the file at `path`: no folder on the way and not
    /// the file is hidden or left out by a `.ignore` file of a folder above it. The deepest
    /// `.ignore` file whose patterns name an entry decides, and a pattern that keeps an entry
    /// also keeps it when it is hidden.
    fn walked(ignores: &HashMap<String, Gitignore>, root: &str, path: &str) -> bool {
        let start = if root.is_empty() { 0 } else { root.len() + 1 };
        let parts: Vec<&str> = path[start..].split('/').collect();
        let mut end = start;
        for (nth, part) in parts.iter().enumerate() {
            end += part.len();
            let entry = &path[..end];
            let is_dir = nth + 1 < parts.len();
            let mut folder = entry.rsplit_once('/').map_or("", |(folder, _)| folder);
            let decided = loop {
                let named = (ignores.get(folder)).map_or(Match::None, |ignore| {
                    ignore.matched(Path::new(entry), is_dir)
                });
                if !named.is_none() || folder.is_empty() {
                    break named;
                }
                folder = folder.rsplit_once('/').map_or("", |(above, _)| above);
            };
            if decided.is_ignore() || (decided.is_none() && part.starts_with('.')) {
                return false;
            }
            end += 1;
        }
        true
    }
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
