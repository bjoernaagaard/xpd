//! The file that a fix edits.

use ruff_notebook::CellOffsets;
use xpd_python::PyNode;

/// A file before a fix.
#[derive(Clone, Copy)]
pub struct FileSource<'a> {
    pub(crate) text: &'a str,
    /// The module node. `None` when the file is not Python.
    pub(crate) root: Option<PyNode<'a>>,
    pub(crate) cells: Option<&'a CellOffsets>,
}

impl<'a> FileSource<'a> {
    pub fn python(root: PyNode<'a>) -> Self {
        Self {
            text: root.source(),
            root: Some(root),
            cells: None,
        }
    }

    /// The code cells of a notebook, joined to one text. `cells` says where each one ends.
    pub fn notebook(root: PyNode<'a>, cells: &'a CellOffsets) -> Self {
        Self {
            cells: Some(cells),
            ..Self::python(root)
        }
    }

    /// A file in another language.
    pub fn text(text: &'a str) -> Self {
        Self {
            text,
            root: None,
            cells: None,
        }
    }
}
