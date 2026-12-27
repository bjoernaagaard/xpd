//! Notebook source and cell boundaries for linting and fixes.

use std::ops::Range;

use xpd_fix::FileSource;
use xpd_python::SyntaxView;
use xpd_python::notebook::NotebookDocument;
pub use xpd_python::notebook::{
    CellOffsets, NotebookCellLocation, NotebookEditError, NotebookError,
};

#[derive(Debug, Clone)]
pub struct NotebookFile(NotebookDocument);

impl NotebookFile {
    pub fn from_json(json: &str) -> Result<Self, NotebookError> {
        NotebookDocument::from_source_code(json).map(Self)
    }

    pub fn source_code(&self) -> &str {
        self.0.source_code()
    }

    pub fn cell_offsets(&self) -> &CellOffsets {
        self.0.cell_offsets()
    }

    pub fn cell_for_line(&self, line: usize) -> Option<NotebookCellLocation> {
        self.0.cell_for_line(line)
    }

    pub fn syntax_view(&self) -> SyntaxView {
        SyntaxView::from_parsed(self.source_code(), &self.0.parse())
    }

    /// The view must describe the current joined source of this notebook.
    pub fn file_source<'a>(&'a self, view: &'a SyntaxView) -> FileSource<'a> {
        FileSource::notebook(view.root(self.source_code()), self.cell_offsets())
    }

    /// Edits use byte ranges in the original joined source. A failed batch leaves it unchanged.
    pub fn apply_edits(
        &mut self,
        edits: &[(Range<usize>, String)],
    ) -> Result<String, NotebookEditError> {
        self.0.apply_text_edits(edits)
    }
}
