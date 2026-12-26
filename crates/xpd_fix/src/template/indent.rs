//! Moves code with several lines to another indent.

use std::borrow::Cow;
use std::ops::Range;

use xpd_rule_ir::last_indent;

/// `text`, which is indented by `from` spaces, indented by `to`. The first line keeps its start,
/// because it goes behind other code.
pub(super) fn shift(text: &str, from: u32, to: u32) -> Cow<'_, str> {
    if from == to || !text.contains('\n') {
        return Cow::Borrowed(text);
    }
    let spaces = " ".repeat(from.abs_diff(to) as usize);
    if from < to {
        return Cow::Owned(text.replace('\n', &format!("\n{spaces}")));
    }
    let lines = text.split('\n');
    let lines: Vec<&str> = lines
        .map(|line| line.strip_prefix(&*spaces).unwrap_or(line))
        .collect();
    Cow::Owned(lines.join("\n"))
}

/// The code at `range`, indented by `to`.
pub(super) fn copy(source: &str, range: Range<usize>, to: u32) -> Cow<'_, str> {
    let from = last_indent(&source[..range.start]);
    shift(&source[range], from, to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn later_lines_move_with_the_first_one() {
        assert_eq!(shift("f(\n  a,\n\n)", 0, 2), "f(\n    a,\n  \n  )");
        assert_eq!(shift("f(\n    a,\n\n  )", 2, 0), "f(\n  a,\n\n)");
        assert_eq!(shift("a", 0, 4), "a");
        let source = "if x:\n    f(\n        a)\n";
        assert_eq!(copy(source, 10..source.len() - 1, 0), "f(\n    a)");
    }
}
