//! Checked byte-edit application, Python syntax validation, and atomic journaled file writes.

use crate::journal::Journal;
use anyhow::{Result, ensure};
use ast_grep_core::Language;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub(crate) struct ByteEdit {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) replacement: String,
}

pub(crate) fn validate_python_syntax(path: &Path, source: &str) -> Result<()> {
    xpd_python::parse_python(source).map_err(|error| {
        anyhow::anyhow!(
            "rewritten {} failed Python syntax validation: {error}",
            path.display()
        )
    })
}

/// Checks whether `name` is a syntactically valid non-keyword Python identifier.
pub(crate) fn is_valid_python_identifier(name: &str) -> bool {
    const KEYWORDS: &[&str] = &[
        "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class",
        "continue", "def", "del", "elif", "else", "except", "finally", "for", "from", "global",
        "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return",
        "try", "while", "with", "yield",
    ];
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first == '_' || first.is_alphabetic()) {
        return false;
    }
    chars.all(|c| c == '_' || c.is_alphanumeric()) && !KEYWORDS.contains(&name)
}

pub(crate) fn apply_byte_edits(source: &str, edits: Vec<ByteEdit>) -> String {
    if edits.is_empty() {
        return source.to_owned();
    }
    let mut seen_inserts = BTreeSet::new();
    let mut indexed: Vec<(usize, ByteEdit)> = edits
        .into_iter()
        .enumerate()
        .filter(|(_, edit)| {
            edit.start != edit.end || seen_inserts.insert((edit.start, edit.replacement.clone()))
        })
        .collect();
    indexed.sort_by(|(ia, a), (ib, b)| {
        b.start
            .cmp(&a.start)
            .then_with(|| b.end.cmp(&a.end))
            .then_with(|| {
                if a.start == a.end && b.start == b.end {
                    ib.cmp(ia)
                } else {
                    ia.cmp(ib)
                }
            })
    });
    let mut seen_spans = BTreeSet::new();
    let mut updated = source.to_owned();
    let mut last_start = usize::MAX;
    for (_, edit) in indexed {
        if edit.start > edit.end || edit.end > source.len() || edit.end > last_start {
            continue;
        }
        if edit.start != edit.end && !seen_spans.insert((edit.start, edit.end)) {
            continue;
        }
        updated.replace_range(edit.start..edit.end, &edit.replacement);
        last_start = edit.start;
    }
    updated
}

pub(crate) fn collect_python_files(root: &Path) -> Result<Vec<PathBuf>> {
    crate::source::files_under(root, &[root.to_path_buf()], |p| {
        ast_grep_language::SupportLang::from_path(p) == Some(ast_grep_language::SupportLang::Python)
    })
}

#[derive(Debug)]
pub(crate) struct FileEdit<'a> {
    pub(crate) path: &'a Path,
    pub(crate) before: Option<&'a str>,
    pub(crate) after: Option<&'a str>,
}

pub(crate) fn write_python_files(root: &Path, edits: &[FileEdit<'_>]) -> Result<()> {
    for edit in edits {
        if let Some(after) = edit.after {
            validate_python_syntax(edit.path, after)?;
        }
    }
    write_journaled_files(root, edits)
}

pub(crate) fn write_journaled_files(root: &Path, edits: &[FileEdit<'_>]) -> Result<()> {
    let mut files = Vec::new();
    for edit in edits {
        let relative = edit.path.strip_prefix(root)?;
        ensure!(
            relative
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
                && edit
                    .path
                    .parent()
                    .is_some_and(|p| fs::canonicalize(p).is_ok_and(|dir| dir.starts_with(root)))
                && !edit.path.is_symlink(),
            "edit escapes workspace: {}",
            edit.path.display()
        );
        files.push(relative.to_path_buf());
    }
    Journal::transaction(root, &files, || {
        for edit in edits {
            ensure!(
                crate::journal::read(edit.path)?.as_deref() == edit.before,
                "file changed during planning: {}",
                edit.path.display()
            );
            ensure!(
                !fs::metadata(edit.path).is_ok_and(|m| m.permissions().readonly()),
                "cannot write read-only file {}",
                edit.path.display()
            );
            match edit.after {
                Some(after) => crate::journal::replace(edit.path, after)?,
                None => fs::remove_file(edit.path)?,
            }
        }
        Ok(())
    })
}
