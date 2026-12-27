//! Jupyter notebooks as Python source.
//!
//! A [`NotebookDocument`] joins the Python code cells of an `.ipynb` file into one source text.
//! Each cell ends with a newline that the notebook itself does not hold. Markdown cells, raw cells
//! and cells of another language, such as a `%%bash` cell, are not in the joined text. Edits are
//! byte ranges of the joined text, and each one stays inside one cell.

use std::fmt;
use std::ops::Range;

use ruff_diagnostics::SourceMap;
use ruff_notebook::Notebook;
pub use ruff_notebook::{CellOffsets, NotebookError, NotebookIndex};
use ruff_python_ast::ModModule;
use ruff_python_parser::{Mode, ParseOptions, Parsed, parse_cells_unchecked};
use ruff_source_file::{OneIndexed, UniversalNewlines};
use ruff_text_size::{TextRange, TextSize};

/// A place in a notebook.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NotebookCellLocation {
    /// The number of the cell among all cells of the notebook, from 1. Markdown cells count.
    pub cell: usize,
    /// The line in that cell, from 1.
    pub line: usize,
}

/// An edit that would change two cells, or remove the newline that ends a cell in the joined text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CrossCellEditError {
    /// The first byte of the edit in the joined text.
    pub start: usize,
    /// The byte after the edit in the joined text.
    pub end: usize,
}

impl fmt::Display for CrossCellEditError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "the edit of bytes {}..{} crosses from one notebook cell into the next",
            self.start, self.end
        )
    }
}

impl std::error::Error for CrossCellEditError {}

/// Why [`NotebookDocument::apply_text_edits`] changed nothing.
#[derive(Debug)]
pub enum NotebookEditError {
    CrossCell(CrossCellEditError),
    /// The two ranges write over each other.
    Overlap(Range<usize>, Range<usize>),
    /// The range is reversed, ends after the joined text, or splits a character.
    InvalidRange(Range<usize>),
    /// The notebook has no Python code cell that could take the edit.
    NoCodeCell,
    /// The notebook could not be written.
    Write(NotebookError),
}

impl fmt::Display for NotebookEditError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CrossCell(error) => error.fmt(formatter),
            Self::Overlap(first, second) => write!(
                formatter,
                "the edits of bytes {first:?} and {second:?} write over each other"
            ),
            Self::InvalidRange(range) => write!(
                formatter,
                "bytes {range:?} are no valid range of the notebook source"
            ),
            Self::NoCodeCell => formatter.write_str("the notebook has no Python code cell to edit"),
            Self::Write(error) => write!(formatter, "the notebook could not be written: {error}"),
        }
    }
}

impl std::error::Error for NotebookEditError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::CrossCell(error) => Some(error),
            Self::Write(error) => Some(error),
            Self::Overlap(..) | Self::InvalidRange(_) | Self::NoCodeCell => None,
        }
    }
}

impl From<CrossCellEditError> for NotebookEditError {
    fn from(error: CrossCellEditError) -> Self {
        Self::CrossCell(error)
    }
}

/// A byte offset of the joined text. An offset that is too large for any source stays too large.
fn offset(at: usize) -> TextSize {
    TextSize::try_from(at).unwrap_or(TextSize::new(u32::MAX))
}

/// Parses each cell of the joined text `source` on its own, with the `IPython` commands that a
/// notebook allows. The nodes keep their offsets in `source`.
pub(crate) fn parse_cells(source: &str, cells: &CellOffsets) -> Parsed<ModModule> {
    parse_cells_unchecked(
        source,
        cells.content_ranges(),
        &ParseOptions::from(Mode::Ipython),
    )
}

/// A Jupyter notebook and the joined source of its Python code cells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotebookDocument {
    notebook: Notebook,
}

impl NotebookDocument {
    /// Reads the JSON text of an `.ipynb` file.
    pub fn from_source_code(raw_json: &str) -> Result<Self, NotebookError> {
        Notebook::from_source_code(raw_json).map(|notebook| Self { notebook })
    }

    /// The joined Python code cells, each followed by one newline.
    pub fn source_code(&self) -> &str {
        self.notebook.source_code()
    }

    /// The byte offsets in [`Self::source_code`] where the code cells start and end.
    pub fn cell_offsets(&self) -> &CellOffsets {
        self.notebook.cell_offsets()
    }

    /// The table that maps lines of [`Self::source_code`] to cells. Its rows and cells count from 1.
    pub fn index(&self) -> &NotebookIndex {
        self.notebook.index()
    }

    /// The syntax tree of the code cells, with offsets in [`Self::source_code`]. Each cell is
    /// parsed on its own, so an error in one cell leaves the others intact.
    pub fn parse(&self) -> Parsed<ModModule> {
        parse_cells(self.source_code(), self.cell_offsets())
    }

    /// Whether each code cell is valid on its own as `IPython` code, which includes magic lines,
    /// `x = !ls` and `frame?`. [`parses_python_cells`](crate::parses_python_cells) is stricter and
    /// takes only magic lines.
    pub fn has_valid_syntax(&self) -> bool {
        self.parse().errors().is_empty()
    }

    /// The cell that holds a line of [`Self::source_code`]. The argument, the cell and the line in
    /// the cell all count from 1. `None` for line 0 and for a line after the last cell.
    pub fn cell_for_line(&self, joined_one_based_line: usize) -> Option<NotebookCellLocation> {
        let row = OneIndexed::new(joined_one_based_line)?;
        let index = self.index();
        let location = NotebookCellLocation {
            cell: index.cell(row)?.get(),
            line: index.cell_row(row)?.get(),
        };
        self.source_code()
            .universal_newlines()
            .nth(row.to_zero_indexed())
            .map(|_| location)
    }

    /// Checks that an edit of the bytes `start_byte..end_byte` of [`Self::source_code`] stays in
    /// one cell. The newline that ends a cell belongs to no edit. An insertion where two cells
    /// meet goes into the second one.
    pub fn check_edit_within_cell(
        &self,
        start_byte: usize,
        end_byte: usize,
    ) -> Result<(), CrossCellEditError> {
        let (start, end) = (start_byte.min(end_byte), start_byte.max(end_byte));
        let range = TextRange::new(offset(start), offset(end));
        if self.cell_offsets().has_cell_boundary(range) {
            return Err(CrossCellEditError { start, end });
        }
        Ok(())
    }

    /// Writes each text over its byte range of [`Self::source_code`], and returns the JSON of the
    /// changed notebook. Every range refers to the source before the call. The edits can come in
    /// any order, and insertions at one place keep theirs. After an error the notebook is
    /// unchanged.
    ///
    /// Markdown cells, outputs, metadata and the code of the other cells stay as they are. The
    /// JSON is laid out the way Ruff does it: keys are sorted, code is a list of lines, and a cell
    /// of format 4.5 or later that has no `id` gets one.
    pub fn apply_text_edits(
        &mut self,
        edits: &[(Range<usize>, String)],
    ) -> Result<String, NotebookEditError> {
        if edits.is_empty() {
            return self.to_json_string().map_err(NotebookEditError::Write);
        }
        if self.cell_offsets().ranges().next().is_none() {
            return Err(NotebookEditError::NoCodeCell);
        }
        let source = self.source_code();
        let mut ordered: Vec<&(Range<usize>, String)> = edits.iter().collect();
        ordered.sort_by_key(|(range, _)| (range.start, range.end));
        for (range, _) in &ordered {
            if source.get(range.clone()).is_none() {
                return Err(NotebookEditError::InvalidRange(range.clone()));
            }
            self.check_edit_within_cell(range.start, range.end)?;
        }
        for pair in ordered.windows(2) {
            let (first, second) = (&pair[0].0, &pair[1].0);
            if first.end > second.start {
                return Err(NotebookEditError::Overlap(first.clone(), second.clone()));
            }
        }

        let mut transformed = String::with_capacity(source.len());
        let mut map = SourceMap::default();
        let mut copied = 0;
        for (range, text) in ordered {
            transformed.push_str(&source[copied..range.start]);
            map.push_marker(offset(range.start), TextSize::of(&transformed));
            transformed.push_str(text);
            map.push_marker(offset(range.end), TextSize::of(&transformed));
            copied = range.end;
        }
        transformed.push_str(&source[copied..]);

        let mut notebook = self.notebook.clone();
        notebook.update(&map, transformed);
        let changed = Self { notebook };
        let json = changed.to_json_string().map_err(NotebookEditError::Write)?;
        *self = changed;
        Ok(json)
    }

    /// The JSON text of the notebook, as an `.ipynb` file holds it.
    pub fn to_json_string(&self) -> Result<String, NotebookError> {
        let mut json = Vec::new();
        self.notebook.write(&mut json)?;
        Ok(String::from_utf8(json).expect("the JSON writer only writes UTF-8"))
    }
}

#[cfg(test)]
mod tests {
    use ruff_notebook::Cell;

    use super::*;

    const NOTEBOOK: &str = r##"{
 "cells": [
  {
   "cell_type": "markdown",
   "id": "intro",
   "metadata": {"tags": ["keep"]},
   "source": ["# Title\n", "x = 1"]
  },
  {
   "cell_type": "code",
   "execution_count": 3,
   "id": "load",
   "metadata": {"collapsed": true},
   "outputs": [{"name": "stdout", "output_type": "stream", "text": ["héllo\n"]}],
   "source": ["%matplotlib inline\n", "import pandas as pd\n", "x = 1"]
  },
  {
   "cell_type": "code",
   "execution_count": null,
   "id": "shell",
   "metadata": {},
   "outputs": [],
   "source": ["%%bash\n", "ls (\n"]
  },
  {
   "cell_type": "code",
   "execution_count": null,
   "id": "show",
   "metadata": {},
   "outputs": [],
   "source": ["y = 'é'\n", "files = !ls\n", "pd?"]
  }
 ],
 "metadata": {"kernelspec": {"display_name": "Py", "language": "python", "name": "py"}, "custom": [1]},
 "nbformat": 4,
 "nbformat_minor": 5
}
"##;

    const JOINED: &str =
        "%matplotlib inline\nimport pandas as pd\nx = 1\ny = 'é'\nfiles = !ls\npd?\n";

    fn document() -> NotebookDocument {
        NotebookDocument::from_source_code(NOTEBOOK).unwrap()
    }

    fn at(part: &str) -> Range<usize> {
        let start = JOINED.find(part).unwrap();
        start..start + part.len()
    }

    /// A notebook with one code cell for each of `cells`.
    fn code_cells(cells: &[&str]) -> NotebookDocument {
        let cells: Vec<String> = cells
            .iter()
            .map(|source| {
                format!(
                    r#"{{"cell_type":"code","execution_count":null,"metadata":{{}},"outputs":[],"source":{source:?}}}"#
                )
            })
            .collect();
        NotebookDocument::from_source_code(&format!(
            r#"{{"cells":[{}],"metadata":{{}},"nbformat":4,"nbformat_minor":4}}"#,
            cells.join(",")
        ))
        .unwrap()
    }

    fn sources(document: &NotebookDocument) -> Vec<String> {
        (document.notebook.cells().iter())
            .map(|cell| cell.source().to_string())
            .collect()
    }

    #[test]
    fn code_cells_join_without_markdown_and_other_languages() {
        let document = document();
        assert_eq!(document.source_code(), JOINED);
        assert_eq!(document.cell_offsets().ranges().count(), 2);
        assert!(document.has_valid_syntax());
        assert_eq!(document.parse().syntax().body.len(), 6);
    }

    #[test]
    fn text_that_is_no_notebook_is_an_error() {
        assert!(matches!(
            NotebookDocument::from_source_code("x = 1\n"),
            Err(NotebookError::InvalidJson(_))
        ));
        assert!(matches!(
            NotebookDocument::from_source_code("{}"),
            Err(NotebookError::InvalidSchema(_))
        ));
    }

    #[test]
    fn each_cell_must_be_valid_on_its_own() {
        assert!(!code_cells(&["x = (1,", "2)"]).has_valid_syntax());
        assert!(code_cells(&["x = (1,\n2)", "%time f()"]).has_valid_syntax());
    }

    #[test]
    fn a_joined_line_maps_to_its_cell_and_line() {
        let document = document();
        let places: Vec<_> = (0..=8)
            .map(|line| {
                document
                    .cell_for_line(line)
                    .map(|place| (place.cell, place.line))
            })
            .collect();
        assert_eq!(
            places,
            [
                None,
                Some((2, 1)),
                Some((2, 2)),
                Some((2, 3)),
                Some((4, 1)),
                Some((4, 2)),
                Some((4, 3)),
                None,
                None,
            ]
        );
    }

    #[test]
    fn an_edit_in_one_cell_keeps_everything_else() {
        let mut document = document();
        let before = document.clone();
        let json = document
            .apply_text_edits(&[
                (at("'é'"), "'ü'\nz = 2".to_owned()),
                (at("x = 1"), "x = 10".to_owned()),
            ])
            .unwrap();
        let expected = JOINED
            .replace("x = 1", "x = 10")
            .replace("'é'", "'ü'\nz = 2");
        assert_eq!(document.source_code(), expected);
        let again = NotebookDocument::from_source_code(&json).unwrap();
        assert_eq!(again, document);
        assert!(again.has_valid_syntax());
        assert!(json.ends_with("}\n") && json.contains("\"custom\"") && json.contains("héllo"));

        let (old, new) = (before.notebook.cells(), again.notebook.cells());
        assert_eq!(old.len(), new.len());
        assert_eq!((&old[0], &old[2]), (&new[0], &new[2]));
        let (Cell::Code(old), Cell::Code(new)) = (&old[1], &new[1]) else {
            panic!("the second cell holds code");
        };
        assert_eq!(old.outputs, new.outputs);
        assert_eq!(old.metadata, new.metadata);
        assert_eq!(
            (old.execution_count, &old.id),
            (new.execution_count, &new.id)
        );
        assert_eq!(
            again.cell_for_line(5),
            Some(NotebookCellLocation { cell: 4, line: 2 })
        );
    }

    #[test]
    fn no_edits_change_no_cell() {
        let mut document = document();
        let json = document.apply_text_edits(&[]).unwrap();
        assert_eq!(
            NotebookDocument::from_source_code(&json).unwrap(),
            self::document()
        );
    }

    #[test]
    fn an_edit_across_two_cells_is_refused() {
        let mut document = document();
        let range = at("1\ny");
        let error = document
            .check_edit_within_cell(range.start, range.end)
            .unwrap_err();
        assert_eq!((error.start, error.end), (range.start, range.end));
        assert!(error.to_string().contains("crosses from one notebook cell"));
        let refused = document
            .apply_text_edits(&[(at("import"), "from".to_owned()), (range, "2".to_owned())])
            .unwrap_err();
        assert!(matches!(refused, NotebookEditError::CrossCell(found) if found == error));
        assert_eq!(document, self::document());

        let end = at("x = 1").end;
        assert!(document.check_edit_within_cell(end, end + 1).is_err());
        assert!(document.check_edit_within_cell(end, end).is_ok());
        assert!(document.check_edit_within_cell(end + 1, end + 2).is_ok());
        assert!(document.check_edit_within_cell(0, usize::MAX).is_err());
    }

    #[test]
    fn edits_that_overlap_or_leave_the_source_are_refused() {
        let mut document = document();
        let edit = |range: Range<usize>| (range, "a".to_owned());
        assert!(matches!(
            document.apply_text_edits(&[edit(21..25), edit(19..22)]),
            Err(NotebookEditError::Overlap(..))
        ));
        let inside = at("é").start + 1;
        let past = JOINED.len() + 1;
        #[expect(
            clippy::reversed_empty_ranges,
            reason = "the test needs a reversed range"
        )]
        for range in [inside..inside, past..past, 4..2] {
            assert!(matches!(
                document.apply_text_edits(&[edit(range.clone())]),
                Err(NotebookEditError::InvalidRange(found)) if found == range
            ));
        }
        assert_eq!(document, self::document());
    }

    #[test]
    fn an_insertion_where_cells_meet_goes_into_the_second() {
        let mut document = code_cells(&["a = 1", "", "b = 2"]);
        assert_eq!(document.source_code(), "a = 1\n\nb = 2\n");
        let insert = |at: usize, text: &str| (at..at, text.to_owned());
        document
            .apply_text_edits(&[
                insert(7, "c = 3\n"),
                insert(6, "d = 4"),
                insert(5, "0"),
                insert(7, "e = 5\n"),
                insert(13, "f = 6\n"),
            ])
            .unwrap();
        assert_eq!(
            sources(&document),
            ["a = 10", "d = 4", "c = 3\ne = 5\nb = 2\nf = 6"]
        );
    }

    #[test]
    fn a_cell_can_become_empty() {
        let mut document = code_cells(&["a = 1", "b = 2"]);
        document.apply_text_edits(&[(0..5, String::new())]).unwrap();
        assert_eq!(document.source_code(), "\nb = 2\n");
        assert_eq!(sources(&document), ["", "b = 2"]);
    }

    #[test]
    fn a_notebook_without_code_takes_no_edit() {
        let mut document = code_cells(&["%%bash\nls"]);
        assert_eq!(document.cell_for_line(1), None);
        assert!(matches!(
            document.apply_text_edits(&[(0..0, "x = 1".to_owned())]),
            Err(NotebookEditError::NoCodeCell)
        ));
    }
}
