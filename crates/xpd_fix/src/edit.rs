//! Byte edits of one text, and how they become a new text.

use std::ops::Range;

use ruff_diagnostics::Edit;
use ruff_text_size::{Ranged, TextRange, TextSize};

fn offset(at: usize) -> TextSize {
    TextSize::try_from(at).expect("a source file has less than 4 GB")
}

fn text_range(range: &Range<usize>) -> TextRange {
    TextRange::new(offset(range.start), offset(range.end))
}

/// Writes `text` over the bytes `range`. An empty range inserts, and an empty text deletes.
pub fn replace(range: Range<usize>, text: impl Into<String>) -> Edit {
    let text = text.into();
    if text.is_empty() {
        Edit::range_deletion(text_range(&range))
    } else {
        Edit::range_replacement(text, text_range(&range))
    }
}

pub fn insert(at: usize, text: impl Into<String>) -> Edit {
    replace(at..at, text)
}

pub fn delete(range: Range<usize>) -> Edit {
    replace(range, "")
}

/// The bytes that `edit` replaces.
pub fn range_of(edit: &Edit) -> Range<usize> {
    edit.start().to_usize()..edit.end().to_usize()
}

/// The text that `edit` writes.
pub fn text_of(edit: &Edit) -> &str {
    edit.content().unwrap_or_default()
}

/// Whether two edits of `edits`, which are in the order of their ranges, write over each other.
pub(crate) fn overlap(edits: &[Edit]) -> bool {
    edits.windows(2).any(|pair| pair[0].end() > pair[1].start())
}

/// `source` with `edits` applied, which are in the order of their ranges. An edit that starts
/// inside the one before it is left out.
pub fn splice<'e>(source: &str, edits: impl IntoIterator<Item = &'e Edit>) -> String {
    let mut out = String::with_capacity(source.len());
    let mut copied = 0;
    for edit in edits {
        let range = range_of(edit);
        if range.start < copied || range.end > source.len() {
            continue;
        }
        out.push_str(&source[copied..range.start]);
        out.push_str(text_of(edit));
        copied = range.end;
    }
    out.push_str(&source[copied..]);
    out
}

/// The smallest edit that turns `old` into `new`. An editor that applies it keeps its cursor and
/// its folds.
pub fn difference(old: &str, new: &str) -> Edit {
    let same = |(a, b): &(u8, u8)| a == b;
    let head = old.bytes().zip(new.bytes()).take_while(same).count();
    let head = old.floor_char_boundary(head);
    let (old_rest, new_rest) = (old[head..].bytes().rev(), new[head..].bytes().rev());
    let tail = old_rest.zip(new_rest).take_while(same).count();
    let old_end = old.ceil_char_boundary(old.len() - tail);
    let new_end = new.len() - (old.len() - old_end);
    replace(head..old_end, &new[head..new_end])
}

/// The spaces and tabs that the line of `at` starts with.
pub fn line_indent(source: &str, at: usize) -> &str {
    let line = &source[line_start(source, at)..at];
    let indent = line.trim_start_matches([' ', '\t']);
    &line[..line.len() - indent.len()]
}

/// The first byte of the line that holds `at`.
pub fn line_start(source: &str, at: usize) -> usize {
    source[..at].rfind('\n').map_or(0, |newline| newline + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_splice_leaves_out_an_edit_inside_another() {
        let edits = [replace(0..3, "x"), delete(1..2), insert(4, "y")];
        assert!(overlap(&edits));
        assert_eq!(splice("abcdef", &edits), "xdyef");
    }

    #[test]
    fn a_difference_leaves_out_what_is_the_same() {
        assert_eq!(difference("a = b\n", "a = cd\n"), replace(4..5, "cd"));
        assert_eq!(difference("aa\n", "aaa\n"), insert(2, "a"));
        assert_eq!(difference("\"ä\"", "\"ö\""), replace(1..3, "ö"));
        assert_eq!(range_of(&difference("a", "a")), 1..1);
    }

    #[test]
    fn an_indent_ends_at_the_offset() {
        assert_eq!(line_indent("a\n \tb = c\n", 8), " \t");
        assert_eq!(line_indent("a\n    b\n", 4), "  ");
        assert_eq!(line_indent("a b", 2), "");
    }
}
