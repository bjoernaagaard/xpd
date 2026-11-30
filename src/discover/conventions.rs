//! Shared naming conventions used by `discover` and `untangle` across languages.

use std::path::Path;

/// Bare-role module stems that tell a reader nothing in a plain-text search.
pub(crate) const VAGUE_MODULE_STEMS: &[&str] = &[
    "util",
    "utils",
    "helper",
    "helpers",
    "common",
    "misc",
    "config",
    "types",
    "constants",
    "handlers",
];

/// Generic one-word verbs that collide across modules when exported without a domain object.
pub(crate) const GENERIC_VERBS: &[&str] = &[
    "analyze",
    "apply",
    "build",
    "check",
    "clean",
    "compute",
    "convert",
    "create",
    "diff",
    "execute",
    "fetch",
    "filter",
    "format",
    "get",
    "handle",
    "load",
    "make",
    "merge",
    "normalize",
    "parse",
    "prepare",
    "process",
    "read",
    "render",
    "run",
    "sanitize",
    "save",
    "sort",
    "transform",
    "update",
    "validate",
    "write",
];

/// Returns true when `path` is named after a bare role such as `utils.ts` or `helpers/mod.rs`.
pub(crate) fn is_vague_module_path(path: &Path) -> bool {
    let Some(stem) = path.file_stem().and_then(|name| name.to_str()) else {
        return false;
    };
    let lower = stem.to_ascii_lowercase();
    if VAGUE_MODULE_STEMS.contains(&lower.as_str()) {
        return true;
    }
    if matches!(lower.as_str(), "index" | "mod" | "__init__") {
        return path
            .parent()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .is_some_and(|dir| VAGUE_MODULE_STEMS.contains(&dir.to_ascii_lowercase().as_str()));
    }
    false
}

/// Returns true when `name` is an exact lowercase match for one of [`GENERIC_VERBS`].
pub(crate) fn is_generic_verb(name: &str) -> bool {
    GENERIC_VERBS.contains(&name)
}

/// Returns true when `name` matches one of [`GENERIC_VERBS`] regardless of ASCII letter case.
pub(crate) fn is_generic_verb_ascii_case_insensitive(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    GENERIC_VERBS.contains(&lower.as_str())
}

/// Returns true when `text` has no spaces or slashes and places at least two identifier
/// characters immediately before a dot preceding `marker` (for example `github.${entity}`).
pub(crate) fn is_interpolated_dotted_key(text: &str, marker: &str) -> bool {
    if text.chars().any(|ch| ch.is_whitespace() || ch == '/') {
        return false;
    }
    let Some((prefix, _)) = text.split_once(marker) else {
        return false;
    };
    let Some(before_dot) = prefix.strip_suffix('.') else {
        return false;
    };
    let word = before_dot
        .rsplit(|ch: char| !(ch.is_ascii_alphabetic() || ch == '_'))
        .next()
        .unwrap_or_default();
    word.len() >= 2
}
