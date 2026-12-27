//! Byte edits of Python files: how they are applied, checked, and written together.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::Result;
use xpd_fix::{
    Change, Consent, Edit, FileSource, FileWrite, FixError, Imports, Transaction, WorkspaceFix,
};
use xpd_python::SyntaxView;
use xpd_wire::Applicability;

use crate::discovery::{files_under, is_python};

/// The bytes `start..end` of a file and the text that replaces them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ByteEdit {
    pub start: usize,
    pub end: usize,
    pub replacement: String,
}

/// Refuses `source` when it is not valid Python. The error names `path` and the place.
pub fn validate_python_syntax(path: &Path, source: &str) -> Result<()> {
    xpd_python::parse_python(source).map_err(|error| {
        anyhow::anyhow!(
            "rewritten {} failed Python syntax validation: {error}",
            path.display()
        )
    })
}

/// Whether `name` can name a Python variable. Keywords cannot.
pub fn is_valid_python_identifier(name: &str) -> bool {
    const KEYWORDS: &[&str] = &[
        "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class",
        "continue", "def", "del", "elif", "else", "except", "finally", "for", "from", "global",
        "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return",
        "try", "while", "with", "yield",
    ];
    let mut chars = name.chars();
    let starts_name = chars
        .next()
        .is_some_and(|first| first == '_' || first.is_alphabetic());
    starts_name && chars.all(|c| c == '_' || c.is_alphanumeric()) && !KEYWORDS.contains(&name)
}

/// The edits that fit together in a source of `length` bytes, in the order of their ranges. Of
/// two edits that overlap the later one stays. Insertions at one offset keep their order, and an
/// insertion that is repeated counts once.
fn applied_edits(edits: &[ByteEdit], length: usize) -> Vec<&ByteEdit> {
    let mut ordered: Vec<&ByteEdit> = edits
        .iter()
        .filter(|edit| edit.start <= edit.end && edit.end <= length)
        .collect();
    ordered.sort_by_key(|edit| (edit.start, edit.end));
    let mut seen = BTreeSet::new();
    ordered.retain(|edit| {
        let text = (edit.start == edit.end).then_some(edit.replacement.as_str());
        seen.insert((edit.start, edit.end, text))
    });
    let mut last_start = usize::MAX;
    let mut kept: Vec<&ByteEdit> = ordered
        .into_iter()
        .rev()
        .filter(|edit| {
            let fits = edit.end <= last_start;
            if fits {
                last_start = edit.start;
            }
            fits
        })
        .collect();
    kept.reverse();
    kept
}

/// `source` after `edits`. An edit that does not fit in the source, or that overlaps a later one,
/// is left out.
pub fn apply_byte_edits(source: &str, edits: &[ByteEdit]) -> String {
    let mut updated = String::with_capacity(source.len());
    let mut copied = 0;
    for edit in applied_edits(edits, source.len()) {
        updated.push_str(&source[copied..edit.start]);
        updated.push_str(&edit.replacement);
        copied = edit.end;
    }
    updated.push_str(&source[copied..]);
    updated
}

/// What a codemod does to one Python file.
#[derive(Debug, Clone, Copy)]
pub enum FileMutation<'a> {
    /// The path, the text before the edits, and the edits.
    Edit(&'a Path, &'a str, &'a [ByteEdit]),
    Delete(&'a Path),
}

/// Checks `mutations` as one unsafe fix, which may delete only what `consent` allows.
pub fn checked_mutations(
    mutations: &[FileMutation<'_>],
    consent: Consent<'_>,
) -> Result<WorkspaceFix, FixError> {
    let views: Vec<Option<SyntaxView>> = mutations
        .iter()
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
                edits: checked_edits(edits, source),
                imports: Imports::default(),
            },
            (FileMutation::Edit(path, ..) | FileMutation::Delete(path), _) => Change::Delete {
                path: (*path).to_owned(),
            },
        });
    WorkspaceFix::new(Applicability::Unsafe, changes, consent)
}

fn checked_edits(edits: &[ByteEdit], source: &str) -> Vec<Edit> {
    applied_edits(edits, source.len())
        .into_iter()
        .map(|edit| xpd_fix::edit::replace(edit.start..edit.end, edit.replacement.as_str()))
        .collect()
}

pub(super) fn is_stub(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pyi"))
}

pub(super) fn is_python_or_stub(path: &Path) -> bool {
    is_python(path) || is_stub(path)
}

/// The Python modules and stubs below `root` that git does not ignore, outside virtual environments.
pub fn collect_python_files(root: &Path) -> Result<Vec<PathBuf>> {
    files_under(root, &[root.to_path_buf()], is_python_or_stub)
}

/// The text of a file before and after a change. `None` stands for a file that does not exist.
#[derive(Debug, Clone, Copy)]
pub struct FileEdit<'a> {
    pub path: &'a Path,
    pub before: Option<&'a str>,
    pub after: Option<&'a str>,
}

/// Writes `edits` like [`write_journaled_files`], unless one of them leaves invalid Python.
pub fn write_python_files(root: &Path, edits: &[FileEdit<'_>]) -> Result<()> {
    for edit in edits {
        if let Some(after) = edit.after {
            validate_python_syntax(edit.path, after)?;
        }
    }
    write_journaled_files(root, edits)
}

/// Writes `edits` in one transaction, so that every file changes or none does. Each path must be
/// below `root`.
pub fn write_journaled_files(root: &Path, edits: &[FileEdit<'_>]) -> Result<()> {
    let writes = edits
        .iter()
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
