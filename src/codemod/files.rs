//! Checked byte-edit application, Python syntax validation, and atomic journaled file writes.

use anyhow::Result;
use ast_grep_core::Language;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use xpd_fix::{
    Change, Consent, Edit, FileSource, FileWrite, FixError, Imports, Transaction, WorkspaceFix,
};
use xpd_python::SyntaxView;

use crate::fix_safety::Applicability;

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

/// What a codemod does to one Python file.
pub(crate) enum FileMutation<'a> {
    Edit(&'a Path, &'a str, &'a [ByteEdit]),
    Delete(&'a Path),
}

/// The edits of `edits` that [`apply_byte_edits`] applies, in the order of their ranges.
fn applied_edits(edits: &[ByteEdit]) -> Vec<Edit> {
    let mut ordered: Vec<&ByteEdit> = edits.iter().collect();
    ordered.sort_by(|a, b| b.start.cmp(&a.start).then_with(|| b.end.cmp(&a.end)));
    ordered.dedup_by_key(|edit| (edit.start, edit.end));
    let mut last_start = usize::MAX;
    ordered.retain(|edit| {
        let fits = edit.start <= edit.end && edit.end <= last_start;
        if fits {
            last_start = edit.start;
        }
        fits
    });
    (ordered.into_iter().rev())
        .map(|edit| xpd_fix::edit::replace(edit.start..edit.end, edit.replacement.as_str()))
        .collect()
}

/// Checks `mutations` as one unsafe fix, which may delete only what `consent` allows.
pub(crate) fn checked_mutations(
    mutations: &[FileMutation<'_>],
    consent: Consent<'_>,
) -> Result<WorkspaceFix, FixError> {
    let views: Vec<Option<SyntaxView>> = (mutations.iter())
        .map(|mutation| match mutation {
            FileMutation::Edit(_, source, _) => Some(SyntaxView::parse(source)),
            FileMutation::Delete(_) => None,
        })
        .collect();
    let changes = mutations
        .iter()
        .zip(&views)
        .map(|(mutation, view)| match (mutation, view) {
            (FileMutation::Edit(path, source, edits), Some(view)) => Change::Edit {
                path: (*path).to_owned(),
                source: FileSource::python(view.root(source)),
                edits: applied_edits(edits),
                imports: Imports::default(),
            },
            (FileMutation::Edit(path, ..) | FileMutation::Delete(path), _) => Change::Delete {
                path: (*path).to_owned(),
            },
        });
    WorkspaceFix::new(Applicability::Unsafe, changes, consent)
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

/// Writes `edits` in one transaction, so that every file changes or none does.
pub(crate) fn write_journaled_files(root: &Path, edits: &[FileEdit<'_>]) -> Result<()> {
    let writes = (edits.iter())
        .map(|edit| {
            Ok(FileWrite {
                path: edit.path.strip_prefix(root)?,
                before: edit.before,
                after: edit.after,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Transaction::new(root, writes)?.commit()
}
