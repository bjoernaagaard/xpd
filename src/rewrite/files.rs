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
    libcst_native::parse_module(source, None).map_err(|error| {
        anyhow::anyhow!(
            "rewritten {} failed libcst syntax validation: {error:?}",
            path.display()
        )
    })?;
    Ok(())
}

pub(crate) fn apply_byte_edits(source: &str, mut edits: Vec<ByteEdit>) -> String {
    if edits.is_empty() {
        return source.to_owned();
    }
    edits.sort_by(|a, b| b.start.cmp(&a.start).then_with(|| b.end.cmp(&a.end)));
    let mut seen = BTreeSet::new();
    let mut updated = source.to_owned();
    for edit in edits {
        if !seen.insert((edit.start, edit.end)) {
            continue;
        }
        updated.replace_range(edit.start..edit.end, &edit.replacement);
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
        if let Some(after) = edit.after {
            validate_python_syntax(edit.path, after)?;
        }
    }
    Journal::transaction(root, &files, || {
        for edit in edits {
            ensure!(
                crate::journal::read(edit.path)?.as_deref() == edit.before,
                "{} changed during planning",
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
