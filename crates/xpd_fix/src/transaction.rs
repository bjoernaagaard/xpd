//! Writes of several files that happen all together or not at all, also when xpd is killed.
//!
//! A transaction keeps a journal in the folder `.xpd-apply` of the workspace:
//!
//! 1. It makes the folder and locks the `owner` file in it.
//! 2. It writes `manifest.json`, which holds the text of each file before the transaction and the
//!    SHA-256 hash of the text after it.
//! 3. It writes each new text to a temporary file beside its target.
//! 4. It renames each temporary file over its target.
//! 5. It removes the journal.
//!
//! [`Transaction::recover`] brings the files of a killed transaction back to one side. When every
//! rename took place it only removes the journal, and otherwise it puts back the old texts. It
//! can itself be killed and run again.

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read as _, Seek as _, Write as _};
use std::ops::ControlFlow;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::plan::sha256_hex;

const JOURNAL: &str = ".xpd-apply";
const OWNER: &str = "owner";
const MANIFEST: &str = "manifest.json";

/// The text of one file before and after a transaction. `None` stands for no file.
#[derive(Debug, Clone, Copy)]
pub struct FileWrite<'a> {
    /// Relative to the root of the workspace.
    pub path: &'a Path,
    pub before: Option<&'a str>,
    pub after: Option<&'a str>,
}

/// What [`Transaction::recover`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recovered {
    /// No transaction was interrupted.
    Nothing,
    /// Every file had its new text.
    Finished,
    /// These files have their old text again.
    RolledBack(Vec<PathBuf>),
}

/// The steps of a transaction. A test stops at one to play a killed process.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Folder,
    Owner,
    Manifest,
    Staged(PathBuf),
    Renamed(PathBuf),
    Restored(PathBuf),
    ManifestRemoved,
    Removed,
}

type Observer<'o> = &'o dyn Fn(Step) -> ControlFlow<()>;

/// Returns from a function when the observer stops the transaction.
macro_rules! reach {
    ($observer:expr, $step:expr) => {
        if $observer($step).is_break() {
            return Ok(ControlFlow::Break(()));
        }
    };
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    path: PathBuf,
    before: Option<String>,
    before_sha256: Option<String>,
    after_sha256: Option<String>,
    /// The file beside `path` that holds a text before its rename.
    staged: PathBuf,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    entries: Vec<Entry>,
}

const VERSION: u32 = 2;

/// Checked writes to the files of one workspace.
#[derive(Debug)]
pub struct Transaction<'a> {
    root: &'a Path,
    writes: Vec<FileWrite<'a>>,
}

fn hash_of(file: &Path) -> Result<Option<String>> {
    match fs::read(file) {
        Ok(bytes) => Ok(Some(sha256_hex(&bytes))),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("cannot read {}", file.display())),
    }
}

fn remove(file: &Path) -> Result<()> {
    match fs::remove_file(file) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            Err(error).with_context(|| format!("cannot remove {}", file.display()))
        }
        _ => Ok(()),
    }
}

/// Options for a file that only the user can read.
fn private_file() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

/// Writes `text` to `staged`, with the permissions of `target` when that exists.
fn stage(staged: &Path, target: &Path, text: &str) -> Result<()> {
    remove(staged)?;
    let write = || -> std::io::Result<()> {
        let mut file = private_file().create_new(true).open(staged)?;
        file.write_all(text.as_bytes())?;
        if let Ok(metadata) = fs::metadata(target) {
            file.set_permissions(metadata.permissions())?;
        }
        file.sync_all()
    };
    write().with_context(|| format!("cannot write a new {}", target.display()))
}

/// Renames `from` to `to`, so a reader sees the old or the new file.
fn rename(from: &Path, to: &Path) -> Result<()> {
    fs::rename(from, to).with_context(|| format!("cannot replace {}", to.display()))
}

/// The locked journal of one transaction.
struct Journal<'r> {
    root: &'r Path,
    folder: PathBuf,
    /// Holds the lock until it is dropped.
    _owner: File,
}

impl<'r> Journal<'r> {
    /// Makes the journal, or takes over one whose process is gone. `Ok(Break)` when stopped.
    fn open(root: &'r Path, observer: Observer<'_>) -> Result<ControlFlow<(), Self>> {
        let folder = root.join(JOURNAL);
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&folder) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(error).with_context(|| format!("cannot make {}", folder.display()));
            }
        }
        reach!(observer, Step::Folder);
        let busy = || format!("write journal already exists at {}", folder.display());
        let path = folder.join(OWNER);
        let mut owner = (private_file().read(true).truncate(false))
            .open(&path)
            .with_context(busy)?;
        ensure!(owner.try_lock().is_ok(), busy());
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let token = format!("{} {now}", std::process::id());
        owner.set_len(0)?;
        owner.write_all(token.as_bytes())?;
        owner.rewind()?;
        let ours = fs::read_to_string(&path).is_ok_and(|text| text == token);
        ensure!(ours, busy());
        reach!(observer, Step::Owner);
        Ok(ControlFlow::Continue(Self {
            root,
            folder,
            _owner: owner,
        }))
    }

    fn manifest(&self) -> Result<Option<Manifest>> {
        let mut text = String::new();
        match File::open(self.folder.join(MANIFEST)) {
            Ok(mut file) => file.read_to_string(&mut text)?,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let manifest = serde_json::from_str::<Manifest>(&text)
            .ok()
            .filter(|manifest| manifest.version == VERSION);
        let manifest = manifest.with_context(|| {
            format!(
                "write journal already exists at {} from another version of xpd",
                self.folder.display()
            )
        })?;
        Ok(Some(manifest))
    }

    fn write_manifest(&self, entries: Vec<Entry>) -> Result<Manifest> {
        let manifest = Manifest {
            version: VERSION,
            entries,
        };
        let path = self.folder.join(MANIFEST);
        let staged = self.folder.join("manifest.new");
        stage(&staged, &path, &serde_json::to_string(&manifest)?)?;
        rename(&staged, &path)?;
        Ok(manifest)
    }

    /// Puts back the old text of `entries`. Changes nothing when one of the files has a text that
    /// is neither the old nor the new one, because somebody else wrote it.
    fn roll_back(
        &self,
        entries: &[Entry],
        observer: Observer<'_>,
    ) -> Result<ControlFlow<(), Vec<PathBuf>>> {
        let mut changed = Vec::new();
        for entry in entries {
            let now = hash_of(&self.root.join(&entry.path))?;
            if now == entry.before_sha256 {
                continue;
            }
            ensure!(
                now == entry.after_sha256,
                "{} changed after xpd was interrupted. Put it in order and remove {}",
                entry.path.display(),
                self.folder.display()
            );
            changed.push(entry);
        }
        for entry in &changed {
            let path = self.root.join(&entry.path);
            match &entry.before {
                Some(text) => {
                    let staged = self.root.join(&entry.staged);
                    stage(&staged, &path, text)?;
                    rename(&staged, &path)?;
                }
                None => remove(&path)?,
            }
            reach!(observer, Step::Restored(entry.path.clone()));
        }
        let changed = changed.iter().map(|entry| entry.path.clone()).collect();
        Ok(ControlFlow::Continue(changed))
    }

    /// Finishes or undoes what an earlier process left in this journal.
    fn settle(&self, observer: Observer<'_>) -> Result<ControlFlow<(), Recovered>> {
        let Some(manifest) = self.manifest()? else {
            return Ok(ControlFlow::Continue(Recovered::Nothing));
        };
        let entries = &manifest.entries;
        let mut finished = true;
        for entry in entries {
            finished &= hash_of(&self.root.join(&entry.path))? == entry.after_sha256;
        }
        let recovered = if finished {
            Recovered::Finished
        } else {
            match self.roll_back(entries, observer)? {
                ControlFlow::Break(()) => return Ok(ControlFlow::Break(())),
                ControlFlow::Continue(files) => Recovered::RolledBack(files),
            }
        };
        self.discard_staged(entries)?;
        remove(&self.folder.join(MANIFEST))?;
        reach!(observer, Step::ManifestRemoved);
        Ok(ControlFlow::Continue(recovered))
    }

    fn discard_staged(&self, entries: &[Entry]) -> Result<()> {
        entries
            .iter()
            .try_for_each(|entry| remove(&self.root.join(&entry.staged)))
    }

    fn close(self, observer: Observer<'_>) -> Result<ControlFlow<()>> {
        remove(&self.folder.join(MANIFEST))?;
        reach!(observer, Step::ManifestRemoved);
        fs::remove_dir_all(&self.folder)
            .with_context(|| format!("cannot remove {}", self.folder.display()))?;
        reach!(observer, Step::Removed);
        Ok(ControlFlow::Continue(()))
    }
}

fn check_path(root: &Path, relative: &Path) -> Result<()> {
    let path = root.join(relative);
    let inside = (relative.components()).all(|part| matches!(part, Component::Normal(_)))
        && path
            .parent()
            .is_some_and(|parent| fs::canonicalize(parent).is_ok_and(|dir| dir.starts_with(root)))
        && !path.is_symlink();
    ensure!(inside, "edit escapes workspace: {}", path.display());
    Ok(())
}

impl<'a> Transaction<'a> {
    /// Checks that every path stays in `root`, which must be canonical. Writes that change
    /// nothing are left out.
    pub fn new(root: &'a Path, writes: impl IntoIterator<Item = FileWrite<'a>>) -> Result<Self> {
        let writes: Vec<_> = (writes.into_iter())
            .filter(|write| write.before != write.after)
            .collect();
        for write in &writes {
            check_path(root, write.path)?;
        }
        Ok(Self { root, writes })
    }

    /// Writes the files. Every file has its old text again when this returns an error.
    pub fn commit(self) -> Result<()> {
        let _ = self.run(&|_| ControlFlow::Continue(()))?;
        Ok(())
    }

    /// Finishes or undoes the transaction of a killed process in `root`. Fails when that process
    /// is still alive.
    pub fn recover(root: &Path) -> Result<Recovered> {
        let recovered = recover(root, &|_| ControlFlow::Continue(()))?;
        Ok(recovered.continue_value().unwrap_or(Recovered::Nothing))
    }

    fn run(&self, observer: Observer<'_>) -> Result<ControlFlow<()>> {
        if self.writes.is_empty() {
            return Ok(ControlFlow::Continue(()));
        }
        let ControlFlow::Continue(journal) = Journal::open(self.root, observer)? else {
            return Ok(ControlFlow::Break(()));
        };
        match journal.settle(observer)? {
            ControlFlow::Break(()) => return Ok(ControlFlow::Break(())),
            ControlFlow::Continue(Recovered::RolledBack(files)) if !files.is_empty() => {
                let _ = journal.close(observer)?;
                bail!(
                    "put back {} file(s) of an interrupted run of xpd. Run the command again",
                    files.len()
                );
            }
            ControlFlow::Continue(_) => {}
        }
        if let Err(error) = self.check_files() {
            let _ = journal.close(observer)?;
            return Err(error);
        }
        let manifest = journal.write_manifest(self.entries()?)?;
        reach!(observer, Step::Manifest);
        let mut renamed = 0;
        match self.write(&manifest.entries, &mut renamed, observer) {
            Ok(ControlFlow::Continue(())) => journal.close(observer),
            Ok(ControlFlow::Break(())) => Ok(ControlFlow::Break(())),
            Err(error) => {
                let _ = journal
                    .roll_back(&manifest.entries[..renamed], observer)
                    .with_context(|| format!("rollback failed after {error:#}"))?;
                journal.discard_staged(&manifest.entries)?;
                let _ = journal.close(observer)?;
                Err(error.context("put back the prior content of every file"))
            }
        }
    }

    fn entries(&self) -> Result<Vec<Entry>> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let hash = |text: Option<&str>| text.map(|text| sha256_hex(text.as_bytes()));
        let entries = self.writes.iter().enumerate().map(|(index, write)| {
            let name = write.path.file_name().unwrap_or_default().to_string_lossy();
            let staged = format!(".{name}.xpd-{}-{now}-{index}", std::process::id());
            Entry {
                path: write.path.to_owned(),
                before: write.before.map(str::to_owned),
                before_sha256: hash(write.before),
                after_sha256: hash(write.after),
                staged: write.path.with_file_name(staged),
            }
        });
        Ok(entries.collect())
    }

    fn check_files(&self) -> Result<()> {
        self.writes.iter().try_for_each(|write| {
            let path = self.root.join(write.path);
            let old = write.before.map(|text| sha256_hex(text.as_bytes()));
            ensure!(
                hash_of(&path)? == old,
                "file changed during planning: {}",
                path.display()
            );
            ensure!(
                !fs::metadata(&path).is_ok_and(|metadata| metadata.permissions().readonly()),
                "cannot write read-only file {}",
                path.display()
            );
            Ok(())
        })
    }

    fn write(
        &self,
        entries: &[Entry],
        renamed: &mut usize,
        observer: Observer<'_>,
    ) -> Result<ControlFlow<()>> {
        for (write, entry) in self.writes.iter().zip(entries) {
            if let Some(text) = write.after {
                let staged = self.root.join(&entry.staged);
                stage(&staged, &self.root.join(&entry.path), text)?;
                reach!(observer, Step::Staged(entry.path.clone()));
            }
        }
        for (write, entry) in self.writes.iter().zip(entries) {
            let path = self.root.join(&entry.path);
            ensure!(
                hash_of(&path)? == entry.before_sha256,
                "file changed during planning: {}",
                path.display()
            );
            match write.after {
                Some(_) => rename(&self.root.join(&entry.staged), &path)?,
                None => remove(&path)?,
            }
            *renamed += 1;
            reach!(observer, Step::Renamed(entry.path.clone()));
        }
        Ok(ControlFlow::Continue(()))
    }
}

fn recover(root: &Path, observer: Observer<'_>) -> Result<ControlFlow<(), Recovered>> {
    if !root.join(JOURNAL).exists() {
        return Ok(ControlFlow::Continue(Recovered::Nothing));
    }
    let ControlFlow::Continue(journal) = Journal::open(root, observer)? else {
        return Ok(ControlFlow::Break(()));
    };
    let ControlFlow::Continue(recovered) = journal.settle(observer)? else {
        return Ok(ControlFlow::Break(()));
    };
    if journal.close(observer)?.is_break() {
        return Ok(ControlFlow::Break(()));
    }
    Ok(ControlFlow::Continue(recovered))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;

    type Tree = BTreeMap<String, String>;

    fn tree(files: &[(&str, &str)]) -> Tree {
        (files.iter())
            .map(|(path, text)| ((*path).to_owned(), (*text).to_owned()))
            .collect()
    }

    /// `a.py` changes, `b.py` goes, `c.py` is new and `d.py` stays.
    fn old() -> Tree {
        tree(&[
            ("a.py", "a = 1\n"),
            ("b.py", "b = 1\n"),
            ("d.py", "d = 1\n"),
        ])
    }

    fn new() -> Tree {
        tree(&[
            ("a.py", "a = 2\n"),
            ("c.py", "c = 2\n"),
            ("d.py", "d = 1\n"),
        ])
    }

    fn workspace() -> (tempfile::TempDir, PathBuf) {
        let folder = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(folder.path()).unwrap();
        for (path, text) in old() {
            fs::write(root.join(path), text).unwrap();
        }
        (folder, root)
    }

    fn files(root: &Path) -> Tree {
        (fs::read_dir(root).unwrap())
            .map(|entry| entry.unwrap())
            .filter(|entry| entry.file_type().unwrap().is_file())
            .map(|entry| {
                let name = entry.file_name().into_string().unwrap();
                (name, fs::read_to_string(entry.path()).unwrap())
            })
            .collect()
    }

    fn transaction(root: &Path) -> Transaction<'_> {
        let write = |path, before, after| FileWrite {
            path: Path::new(path),
            before,
            after,
        };
        let writes = [
            write("a.py", Some("a = 1\n"), Some("a = 2\n")),
            write("b.py", Some("b = 1\n"), None),
            write("c.py", None, Some("c = 2\n")),
            write("d.py", Some("d = 1\n"), Some("d = 1\n")),
        ];
        Transaction::new(root, writes).unwrap()
    }

    /// An observer that kills the process at step `stop` and says which step that was.
    fn killed_at(stop: usize, run: impl FnOnce(Observer<'_>) -> bool) -> Option<Step> {
        let count = Cell::new(0);
        let last = RefCell::new(None);
        let stopped = run(&|step| {
            count.set(count.get() + 1);
            if count.get() <= stop {
                return ControlFlow::Continue(());
            }
            *last.borrow_mut() = Some(step);
            ControlFlow::Break(())
        });
        assert_eq!(stopped, last.borrow().is_some());
        last.into_inner()
    }

    fn assert_settled(root: &Path, step: &Step) {
        let now = files(root);
        assert!(now == old() || now == new(), "{step:?} left {now:?}");
        assert!(!root.join(JOURNAL).exists(), "{step:?}");
        let last = matches!(step, Step::ManifestRemoved | Step::Removed)
            || *step == Step::Renamed("c.py".into());
        assert_eq!(now == new(), last, "{step:?}");
    }

    #[test]
    fn a_process_killed_at_any_step_leaves_old_or_new_files() {
        let mut steps = Vec::new();
        for stop in 0.. {
            let (_folder, root) = workspace();
            let step = killed_at(stop, |observer| {
                transaction(&root).run(observer).unwrap().is_break()
            });
            let Some(step) = step else {
                assert_eq!(files(&root), new());
                break;
            };
            Transaction::recover(&root).unwrap();
            assert_settled(&root, &step);
            assert_eq!(Transaction::recover(&root).unwrap(), Recovered::Nothing);
            if files(&root) == old() {
                transaction(&root).commit().unwrap();
                assert_eq!(files(&root), new());
            }
            steps.push(step);
        }
        assert_eq!(
            steps,
            [
                Step::Folder,
                Step::Owner,
                Step::Manifest,
                Step::Staged("a.py".into()),
                Step::Staged("c.py".into()),
                Step::Renamed("a.py".into()),
                Step::Renamed("b.py".into()),
                Step::Renamed("c.py".into()),
                Step::ManifestRemoved,
                Step::Removed,
            ]
        );
    }

    #[test]
    fn a_recovery_killed_at_any_step_can_run_again() {
        let mut restored = 0;
        for stop in 0.. {
            let (_folder, root) = workspace();
            let step = killed_at(6, |observer| {
                transaction(&root).run(observer).unwrap().is_break()
            });
            assert_eq!(step, Some(Step::Renamed("b.py".into())));
            let step = killed_at(stop, |observer| {
                recover(&root, observer).unwrap().is_break()
            });
            restored += usize::from(matches!(step, Some(Step::Restored(_))));
            Transaction::recover(&root).unwrap();
            assert_eq!(files(&root), old());
            assert!(!root.join(JOURNAL).exists());
            if step.is_none() {
                break;
            }
        }
        assert_eq!(restored, 2);
    }

    #[test]
    fn the_next_transaction_recovers_the_last_one() {
        let (_folder, root) = workspace();
        killed_at(5, |observer| {
            transaction(&root).run(observer).unwrap().is_break()
        });
        let error = transaction(&root).commit().unwrap_err();
        assert!(
            error.to_string().contains("Run the command again"),
            "{error}"
        );
        assert_eq!(files(&root), old());
        transaction(&root).commit().unwrap();
        assert_eq!(files(&root), new());
    }

    #[test]
    fn recovery_keeps_what_somebody_else_wrote() {
        let (_folder, root) = workspace();
        killed_at(6, |observer| {
            transaction(&root).run(observer).unwrap().is_break()
        });
        fs::write(root.join("a.py"), "a = 3\n").unwrap();
        assert!(Transaction::recover(&root).is_err());
        assert_eq!(files(&root)["a.py"], "a = 3\n");
        assert!(root.join(JOURNAL).join(MANIFEST).exists());
        fs::write(root.join("a.py"), "a = 1\n").unwrap();
        assert_eq!(
            Transaction::recover(&root).unwrap(),
            Recovered::RolledBack(vec!["b.py".into()])
        );
    }

    #[test]
    fn a_running_transaction_keeps_others_out() {
        let (_folder, root) = workspace();
        let step = transaction(&root).run(&|step| {
            if step == Step::Manifest {
                let error = transaction(&root).commit().unwrap_err();
                assert!(error.to_string().contains("journal already exists"));
                assert!(Transaction::recover(&root).is_err());
            }
            ControlFlow::Continue(())
        });
        assert!(step.unwrap().is_continue());
        assert_eq!(files(&root), new());
    }

    #[test]
    fn a_journal_of_an_older_version_stays() {
        let (_folder, root) = workspace();
        fs::create_dir(root.join(JOURNAL)).unwrap();
        let manifest = root.join(JOURNAL).join(MANIFEST);
        fs::write(&manifest, r#"{"files":{"a.py":"a = 0\n"}}"#).unwrap();
        let error = transaction(&root).commit().unwrap_err();
        assert!(error.to_string().contains("another version"), "{error}");
        assert_eq!(files(&root), old());
        assert!(manifest.exists());
    }

    #[test]
    fn a_failed_write_puts_every_file_back() {
        let (_folder, root) = workspace();
        let failed = transaction(&root).run(&|step| {
            if step == Step::Renamed("a.py".into()) {
                fs::write(root.join("b.py"), "b = 3\n").unwrap();
            }
            ControlFlow::Continue(())
        });
        let error = format!("{:#}", failed.unwrap_err());
        assert!(error.contains("put back the prior content"), "{error}");
        let mut expected = old();
        expected.insert("b.py".to_owned(), "b = 3\n".to_owned());
        assert_eq!(files(&root), expected);
        assert!(!root.join(JOURNAL).exists());
    }

    #[test]
    fn a_path_outside_the_workspace_is_refused() {
        let (_folder, root) = workspace();
        for path in ["../a.py", "/a.py", "missing/a.py"] {
            let write = FileWrite {
                path: Path::new(path),
                before: None,
                after: Some(""),
            };
            assert!(Transaction::new(&root, [write]).is_err(), "{path}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_file_keeps_its_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let (_folder, root) = workspace();
        let path = root.join("a.py");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o750)).unwrap();
        transaction(&root).commit().unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o750
        );
        fs::set_permissions(&path, fs::Permissions::from_mode(0o440)).unwrap();
        let write = FileWrite {
            path: Path::new("a.py"),
            before: Some("a = 2\n"),
            after: Some("a = 3\n"),
        };
        let error = Transaction::new(&root, [write]).unwrap().commit();
        assert!(error.unwrap_err().to_string().contains("read-only"));
    }
}
