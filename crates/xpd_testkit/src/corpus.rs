//! The Python files that the oracles read.

use std::path::{Path, PathBuf};
use std::{env, fs};

/// The root of this repository.
pub fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate is two folders below the root")
        .to_owned()
}

/// Every Python file under `samples/`, with its text.
pub fn samples() -> Vec<(PathBuf, String)> {
    python_files(&repository().join("samples"))
}

/// The Python files under the folder that `XPD_ORACLE_CORPUS` names.
pub fn external() -> Option<Vec<(PathBuf, String)>> {
    let root = env::var_os("XPD_ORACLE_CORPUS")?;
    Some(python_files(Path::new(&root)))
}

/// Every Python file under `root` in path order, with its text. Files that are not UTF-8 and
/// folders that start with a dot are left out.
pub fn python_files(root: &Path) -> Vec<(PathBuf, String)> {
    let mut files = Vec::new();
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            let hidden = entry.file_name().to_string_lossy().starts_with('.');
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                if !hidden {
                    folders.push(path);
                }
            } else if path.extension().is_some_and(|extension| extension == "py") {
                if let Ok(text) = fs::read_to_string(&path) {
                    files.push((path, text));
                }
            }
        }
    }
    files.sort();
    files
}
