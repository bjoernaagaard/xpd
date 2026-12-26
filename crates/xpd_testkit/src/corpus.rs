//! The Python files that the oracles read.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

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
    let files = python_files(&repository().join("samples"));
    assert!(!files.is_empty(), "samples/ holds no Python file");
    files
}

/// The line, from 1, that holds the byte `at` of `source`.
pub fn line_of(source: &str, at: usize) -> usize {
    source[..at].matches('\n').count() + 1
}

/// Every Python file under `root` in path order, with its text. Files that are not UTF-8 and
/// folders that start with a dot are left out.
pub fn python_files(root: &Path) -> Vec<(PathBuf, String)> {
    let mut files = Vec::new();
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        let entries = fs::read_dir(&folder)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", folder.display()));
        for entry in entries {
            let entry = entry.expect("the folder can be listed");
            let path = entry.path();
            let hidden = entry.file_name().to_string_lossy().starts_with('.');
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                if !hidden {
                    folders.push(path);
                }
            } else if path.extension().is_some_and(|extension| extension == "py") {
                match fs::read_to_string(&path) {
                    Ok(text) => files.push((path, text)),
                    Err(error) if error.kind() == ErrorKind::InvalidData => {}
                    Err(error) => panic!("cannot read {}: {error}", path.display()),
                }
            }
        }
    }
    files.sort();
    files
}
