//! Source file language detection, relative path formatting, and text loading helpers.

use std::fs;
use std::path::{Path, PathBuf};
pub(crate) use xpd_project::discovery::{files_under, is_notebook, is_python};
use xpd_project::notebook::NotebookFile;

use anyhow::{Context, Result, bail};
use ast_grep_core::Language;
use ast_grep_language::SupportLang;

/// The language of the file at `path`, by its name. A file that names no language is read as
/// Python, so that a script without an extension is linted.
pub(crate) fn language_of(path: &Path) -> SupportLang {
    SupportLang::from_path(path).unwrap_or(SupportLang::Python)
}

/// One file, as a lint run names it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct File<'a> {
    /// The path that the `files` and `ignores` globs of a rule match, which selects the rules
    /// that run.
    pub(crate) path: &'a Path,
    /// Where the file is on disk, from which a rule follows its imports. `None` for code that
    /// is in no file, such as a recipe.
    pub(crate) disk: Option<&'a Path>,
}

impl<'a> File<'a> {
    /// A file that is on disk at the path its rules match.
    pub(crate) fn on_disk(path: &'a Path) -> Self {
        Self {
            path,
            disk: Some(path),
        }
    }
}

/// Whether `path` is a test file, by the names pytest collects.
pub(crate) fn is_test(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    name == "conftest.py"
        || name.starts_with("test_")
        || name.ends_with("_test.py")
        || path.components().any(|part| part.as_os_str() == "tests")
}

/// Resolves `path` against the folder `root`, following symlinks. The last parts of `path` may
/// not exist yet.
///
/// # Errors
///
/// Returns an error if the result is outside `root`, or if a symlink on the way leads nowhere.
pub(crate) fn resolve_inside(root: &Path, path: &Path) -> Result<PathBuf> {
    let root = fs::canonicalize(root).with_context(|| cannot_read(root))?;
    let target = root.join(path);
    let mut existing = target.as_path();
    let mut missing = Vec::new();
    while fs::symlink_metadata(existing).is_err() {
        let (Some(parent), Some(name)) = (existing.parent(), existing.file_name()) else {
            bail!("cannot resolve path '{}'", path.display());
        };
        missing.push(name);
        existing = parent;
    }
    let mut resolved = fs::canonicalize(existing)
        .with_context(|| format!("cannot resolve path '{}'", path.display()))?;
    resolved.extend(missing.into_iter().rev());
    if !resolved.starts_with(&root) {
        bail!(
            "{} is outside the project root {}. Pass a path inside it.",
            path.display(),
            root.display()
        );
    }
    Ok(resolved)
}

pub(crate) fn cannot_read(path: &Path) -> String {
    format!("cannot read {}", path.display())
}

/// Reads `path` as UTF-8, returning `Ok(None)` when the file does not exist.
pub(crate) fn read_optional(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| cannot_read(path)),
    }
}

/// Lint commands name unreadable files on stderr and continue with the rest.
pub(crate) fn read_source(file: File<'_>) -> Option<String> {
    let read = || -> Result<String> {
        let raw = fs::read_to_string(file.disk.unwrap_or(file.path))?;
        if is_notebook(file.path) {
            return Ok(NotebookFile::from_json(&raw)?.source_code().to_owned());
        }
        Ok(raw)
    };
    read()
        .map_err(|error| eprintln!("xpd: {}: {error}", cannot_read(file.path)))
        .ok()
}

/// The Python files under `paths`, each once. Folders respect `.gitignore`.
pub(crate) fn python_files(paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    for path in paths {
        let meta = fs::metadata(path).with_context(|| cannot_read(path))?;
        if meta.is_file() && !is_python(path) {
            bail!(
                "unsupported file type: {} is not a Python file",
                path.display()
            );
        }
    }
    files_under(Path::new(""), paths, is_python)
}
