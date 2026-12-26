//! A file system with in-memory text in front of it.

use std::env::VarError;
use std::io::Result;
use std::sync::Arc;

use ruff_db::files::FilePath;
use ruff_db::system::walk_directory::WalkDirectoryBuilder;
use ruff_db::system::{
    CommandExecutor, DirectoryEntry, MemoryFileSystem, Metadata, System, SystemPath, SystemPathBuf,
    SystemVirtualPath, WhichResult, WritableSystem,
};
use ruff_notebook::{Notebook, NotebookError};
use ruff_python_ast::PySourceType;

/// Reads files from `base`, except those that have unsaved or proposed text in memory.
///
/// A file that exists only in memory shows up in [`System::read_directory`], and not in
/// [`System::walk_directory`], which lists what `base` holds. Clones share the same text.
#[derive(Debug, Clone)]
pub struct OverlaySystem {
    base: Arc<dyn System>,
    edits: MemoryFileSystem,
    unlisted: MemoryFileSystem,
}

impl OverlaySystem {
    pub fn new(base: Arc<dyn System>) -> Self {
        let memory = || MemoryFileSystem::with_current_directory(base.current_directory());
        let (edits, unlisted) = (memory(), memory());
        Self {
            base,
            edits,
            unlisted,
        }
    }

    /// Puts `text` in front of whatever `path` holds. A database that has read `path` must sync it
    /// afterwards.
    pub fn set(&self, path: &SystemPath, text: &str) -> Result<()> {
        self.edits.write_file_all(path, text)
    }

    /// Puts `text` at `path` without a trace in any folder. A path that no database has read can be
    /// set while other threads query, because nothing that they read changes.
    pub fn set_unlisted(&self, path: &SystemPath, text: &str) -> Result<()> {
        self.unlisted.write_file_all(path, text)
    }

    /// The memory that holds a file at `path`.
    fn memory(&self, path: &SystemPath) -> Option<&MemoryFileSystem> {
        [&self.edits, &self.unlisted]
            .into_iter()
            .find(|memory| memory.is_file(path))
    }

    /// Shows the base file at `path` again. Does nothing when `path` has no text in memory.
    pub fn clear(&self, path: &SystemPath) -> Result<()> {
        if self.unlisted.is_file(path) {
            self.unlisted.remove_file(path)?;
        }
        if self.edits.is_file(path) {
            self.edits.remove_file(path)?;
            let mut dir = path.parent();
            while let Some(parent) = dir {
                if parent == self.edits.current_directory()
                    || self
                        .edits
                        .read_directory(parent)
                        .is_ok_and(|mut entries| entries.next().is_some())
                {
                    break;
                }
                if self.edits.remove_directory(parent).is_err() {
                    break;
                }
                dir = parent.parent();
            }
        }
        Ok(())
    }
}

impl System for OverlaySystem {
    fn path_metadata(&self, path: &SystemPath) -> Result<Metadata> {
        if let Some(memory) = self.memory(path) {
            return memory.metadata(path);
        }
        self.base
            .path_metadata(path)
            .or_else(|error| self.edits.metadata(path).map_err(|_| error))
    }

    fn canonicalize_path(&self, path: &SystemPath) -> Result<SystemPathBuf> {
        self.base.canonicalize_path(path).or_else(|error| {
            let memory = self.memory(path).unwrap_or(&self.edits);
            memory.canonicalize(path).map_err(|_| error)
        })
    }

    fn is_same_file(&self, first: &SystemPath, second: &SystemPath) -> Result<bool> {
        Ok(self.canonicalize_path(first)? == self.canonicalize_path(second)?)
    }

    fn is_file_open(&self, path: &FilePath) -> bool {
        self.base.is_file_open(path)
    }

    fn source_type(&self, path: &SystemPath) -> Option<PySourceType> {
        self.base.source_type(path)
    }

    fn virtual_path_source_type(&self, path: &SystemVirtualPath) -> Option<PySourceType> {
        self.base.virtual_path_source_type(path)
    }

    fn which(&self, binary_name: &str) -> WhichResult {
        self.base.which(binary_name)
    }

    fn command_executor(&self) -> Option<&dyn CommandExecutor> {
        self.base.command_executor()
    }

    fn read_to_string(&self, path: &SystemPath) -> Result<String> {
        if let Some(memory) = self.memory(path) {
            return memory.read_to_string(path);
        }
        self.base.read_to_string(path)
    }

    fn read_to_notebook(&self, path: &SystemPath) -> std::result::Result<Notebook, NotebookError> {
        if let Some(memory) = self.memory(path) {
            return Notebook::from_source_code(&memory.read_to_string(path)?);
        }
        self.base.read_to_notebook(path)
    }

    fn read_virtual_path_to_string(&self, path: &SystemVirtualPath) -> Result<String> {
        self.base.read_virtual_path_to_string(path)
    }

    fn read_virtual_path_to_notebook(
        &self,
        path: &SystemVirtualPath,
    ) -> std::result::Result<Notebook, NotebookError> {
        self.base.read_virtual_path_to_notebook(path)
    }

    fn current_directory(&self) -> &SystemPath {
        self.base.current_directory()
    }

    fn user_config_directory(&self) -> Option<SystemPathBuf> {
        self.base.user_config_directory()
    }

    fn cache_dir(&self) -> Option<SystemPathBuf> {
        self.base.cache_dir()
    }

    fn read_directory<'a>(
        &'a self,
        path: &SystemPath,
    ) -> Result<Box<dyn Iterator<Item = Result<DirectoryEntry>> + 'a>> {
        let Ok(edited) = self.edits.read_directory(path) else {
            return self.base.read_directory(path);
        };
        let Ok(listed) = self.base.read_directory(path) else {
            return Ok(Box::new(edited));
        };
        let only_edited = edited.filter(|entry| {
            entry
                .as_ref()
                .is_ok_and(|entry| !self.base.path_exists(entry.path()))
        });
        Ok(Box::new(listed.chain(only_edited)))
    }

    fn walk_directory(&self, path: &SystemPath) -> WalkDirectoryBuilder {
        self.base.walk_directory(path)
    }

    fn env_var(&self, name: &str) -> std::result::Result<String, VarError> {
        self.base.env_var(name)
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

#[cfg(test)]
mod tests {
    use std::fs;

    use ruff_db::system::{OsSystem, TestSystem};

    use super::*;

    fn names(system: &OverlaySystem, path: &str) -> Vec<String> {
        let mut names: Vec<_> = system
            .read_directory(SystemPath::new(path))
            .unwrap()
            .map(|entry| entry.unwrap().path().file_name().unwrap().to_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn text_in_memory_hides_the_base_file_until_it_is_cleared() {
        let base = TestSystem::default();
        base.memory_file_system()
            .write_files_all([("/app/a.py", "saved"), ("/app/b.py", "other")])
            .unwrap();
        let system = OverlaySystem::new(Arc::new(base));
        let a = SystemPath::new("/app/a.py");
        let saved = system.path_metadata(a).unwrap().revision();

        system.set(a, "unsaved").unwrap();
        system.set(SystemPath::new("/app/new.py"), "new").unwrap();
        assert_eq!(system.read_to_string(a).unwrap(), "unsaved");
        assert_ne!(system.path_metadata(a).unwrap().revision(), saved);
        assert_eq!(names(&system, "/app"), ["a.py", "b.py", "new.py"]);

        system.clear(a).unwrap();
        assert_eq!(system.read_to_string(a).unwrap(), "saved");
        assert_eq!(system.path_metadata(a).unwrap().revision(), saved);

        let ghost = SystemPath::new("/app/ghost_pkg/mod.py");
        system.set(ghost, "x = 1").unwrap();
        assert!(system.is_directory(SystemPath::new("/app/ghost_pkg")));
        system.clear(ghost).unwrap();

        let hidden = SystemPath::new("/app/hidden.py");
        system.set_unlisted(hidden, "text").unwrap();
        system.clear(hidden).unwrap();
        assert!(system.read_to_string(hidden).is_err());
        assert!(!system.is_directory(SystemPath::new("/app/ghost_pkg")));
        assert_eq!(names(&system, "/app"), ["a.py", "b.py", "new.py"]);
    }

    #[test]
    fn an_unlisted_file_shows_only_at_its_own_path() {
        let base = TestSystem::default();
        (base.memory_file_system())
            .write_file_all("/app/a.py", "saved")
            .unwrap();
        let system = OverlaySystem::new(Arc::new(base));
        let hidden = SystemPath::new("/app/pkg/hidden.py");
        system.set_unlisted(hidden, "text").unwrap();
        assert_eq!(system.read_to_string(hidden).unwrap(), "text");
        assert!(system.is_file(hidden));
        assert_eq!(names(&system, "/app"), ["a.py"]);
        assert!(!system.is_directory(SystemPath::new("/app/pkg")));
    }

    #[test]
    fn text_in_memory_never_reaches_the_disk() {
        let folder = tempfile::tempdir().unwrap();
        let root = SystemPath::from_std_path(folder.path()).unwrap();
        let file = root.join("a.py");
        fs::write(file.as_std_path(), "saved").unwrap();
        let system = OverlaySystem::new(Arc::new(OsSystem::new(root)));

        system.set(&file, "unsaved").unwrap();
        system.set(&root.join("pkg/new.py"), "new").unwrap();
        assert_eq!(system.read_to_string(&file).unwrap(), "unsaved");
        assert!(system.is_directory(&root.join("pkg")));
        assert_eq!(fs::read_to_string(file.as_std_path()).unwrap(), "saved");
        assert_eq!(names(&system, root.as_str()), ["a.py", "pkg"]);
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }
}
