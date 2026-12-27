//! The dotted names of Python modules, from where their files are.

use std::path::Path;

/// The file that makes a folder a package.
pub const PACKAGE_INIT: &str = "__init__.py";

/// The folder that the absolute imports of a module in `package` start from: the folder that
/// holds the outermost package. A file in no package is a script, and Python starts from the
/// script's own folder.
pub fn import_root(package: &Path, is_file: impl Fn(&Path) -> bool) -> &Path {
    let mut top = package;
    while is_file(&top.join(PACKAGE_INIT)) {
        let Some(above) = top.parent() else {
            break;
        };
        top = above;
    }
    top
}

/// The dotted Python module name of `path` relative to its outermost package root.
pub fn module_name(path: &Path, is_file: impl Fn(&Path) -> bool) -> Option<String> {
    let package = path.parent().unwrap_or(Path::new(""));
    let top = import_root(package, is_file);
    relative_module_name(path.strip_prefix(top).ok()?)
}

/// The dotted name of a Python file relative to its import root.
pub fn relative_module_name(relative: &Path) -> Option<String> {
    let mut parts: Vec<String> = relative
        .components()
        .filter_map(|part| part.as_os_str().to_str().map(str::to_owned))
        .collect();
    let last = parts.pop()?;
    if last == PACKAGE_INIT {
        if parts.is_empty() {
            return None;
        }
    } else {
        let stem = Path::new(&last).file_stem()?.to_str()?.to_owned();
        parts.push(stem);
    }
    Some(parts.join("."))
}
