//! Atomic rollback journal that snapshots and restores files around multi-file rewrites.

#![expect(dead_code, reason = "pending owner-confirmed deletion")]

use std::collections::BTreeMap;
use std::fs;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

/// The journal folder at the project root.
const JOURNAL: &str = ".xpd-apply";
/// The file in the journal that names the process writing.
const OWNER: &str = "owner";
/// The file in the journal that holds the prior content of each file.
const MANIFEST: &str = "manifest.json";

/// The text of `file`, `None` when it does not exist.
pub(crate) fn read(file: &Path) -> Result<Option<String>> {
    match fs::read_to_string(file) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("cannot read {}", file.display())),
    }
}

/// Replaces `file` with `text` in one rename, so a reader sees the old or the new file. The new
/// file is written with mode 0600, so no other user reads it while it is written, and then takes
/// the permissions of the old one.
pub(crate) fn replace(file: &Path, text: &str) -> Result<()> {
    let name = file
        .file_name()
        .context("a file has a name")?
        .to_string_lossy();
    let folder = match file.parent() {
        Some(folder) if !folder.as_os_str().is_empty() => folder,
        _ => Path::new("."),
    };
    let mut temporary = tempfile::Builder::new()
        .prefix(&format!(".{name}.xpd-"))
        .tempfile_in(folder)
        .with_context(|| format!("cannot write a new {}", file.display()))?;
    temporary
        .write_all(text.as_bytes())
        .with_context(|| format!("cannot write {}", temporary.path().display()))?;
    if let Ok(metadata) = fs::metadata(file) {
        fs::set_permissions(temporary.path(), metadata.permissions()).with_context(|| {
            format!(
                "cannot set the permissions of {}",
                temporary.path().display()
            )
        })?;
    }
    temporary
        .persist(file)
        .map_err(|error| error.error)
        .with_context(|| format!("cannot replace {}", file.display()))?;
    Ok(())
}

/// The prior content of each file an apply touches. `None` for a file that did not exist.
#[derive(Debug, Serialize, Deserialize)]
struct Manifest {
    files: BTreeMap<PathBuf, Option<String>>,
}

/// The journal of one apply, at the root of the project it writes.
#[derive(Debug)]
pub(crate) struct Journal {
    root: PathBuf,
    folder: PathBuf,
}

impl Journal {
    pub(crate) fn transaction(
        root: &Path,
        files: &[PathBuf],
        write: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let journal = Self::begin(root, files)?;
        match write() {
            Ok(()) => journal.finish(),
            Err(error) => {
                journal
                    .restore()
                    .with_context(|| format!("rollback failed after {error:#}"))?;
                Err(error.context("put back the prior content of every file"))
            }
        }
    }

    /// Makes the journal, which fails while another apply holds it, and saves the prior content
    /// of `files`, each relative to `root`.
    fn begin(root: &Path, files: &[PathBuf]) -> Result<Self> {
        let folder = root.join(JOURNAL);
        match crate::private::create_dir(&folder) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                bail!("write journal already exists at {}", folder.display())
            }
            Err(error) => {
                return Err(error).with_context(|| format!("cannot make {}", folder.display()));
            }
        }
        let journal = Self {
            root: root.to_path_buf(),
            folder,
        };
        if let Err(error) = journal.back_up(files) {
            journal
                .finish()
                .context("cannot remove incomplete journal")?;
            return Err(error);
        }
        Ok(journal)
    }

    fn back_up(&self, files: &[PathBuf]) -> Result<()> {
        crate::private::write_new(&self.folder.join(OWNER), &std::process::id().to_string())?;
        let mut manifest = Manifest {
            files: BTreeMap::new(),
        };
        for file in files {
            manifest
                .files
                .insert(file.clone(), read(&self.root.join(file))?);
        }
        replace(
            &self.folder.join(MANIFEST),
            &serde_json::to_string(&manifest)?,
        )?;
        Ok(())
    }

    /// Puts back the prior content of every file, removes the journal and returns the files.
    fn restore(&self) -> Result<Vec<PathBuf>> {
        let manifest = match fs::read_to_string(self.folder.join(MANIFEST)) {
            Ok(text) => serde_json::from_str::<Manifest>(&text)
                .with_context(|| format!("{} does not parse", self.folder.display()))?,
            Err(error) if error.kind() == ErrorKind::NotFound => Manifest {
                files: BTreeMap::new(),
            },
            Err(error) => return Err(error.into()),
        };
        for (file, content) in &manifest.files {
            let path = self.root.join(file);
            match content {
                Some(text) if fs::read(&path).is_ok_and(|bytes| bytes == text.as_bytes()) => {}
                Some(text) => replace(&path, text)?,
                None => match fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                },
            }
        }
        fs::remove_dir_all(&self.folder)
            .with_context(|| format!("cannot remove {}", self.folder.display()))?;
        Ok(manifest.files.into_keys().collect())
    }

    fn finish(self) -> Result<()> {
        fs::remove_dir_all(&self.folder)
            .with_context(|| format!("cannot remove {}", self.folder.display()))
    }
}
