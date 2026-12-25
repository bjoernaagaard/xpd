//! Whether text is valid Python, by the parser of Ruff.

use ruff_python_ast::Expr;
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::visitor::source_order::{SourceOrderVisitor, walk_expr};
use ruff_python_parser::{Mode, ParseOptions, parse, parse_module};
use ruff_source_file::LineIndex;
use ruff_text_size::Ranged;

struct ExprEscapeFinder {
    found: bool,
}

impl<'a> SourceOrderVisitor<'a> for ExprEscapeFinder {
    fn visit_expr(&mut self, expr: &'a Expr) {
        if matches!(expr, Expr::IpyEscapeCommand(_)) {
            self.found = true;
            return;
        }
        if !self.found {
            walk_expr(self, expr);
        }
    }
}

/// Parses a Python module. The error names the first syntax error and its line and column.
pub fn parse_python(source: &str) -> Result<(), String> {
    let Err(error) = parse_module(source) else {
        return Ok(());
    };
    let place = LineIndex::from_source_text(source).line_column(error.start(), source);
    Err(format!(
        "{} at line {}, column {}",
        error.error, place.line, place.column
    ))
}

/// Whether `source` is a valid Python module.
pub fn parses_python(source: &str) -> bool {
    parse_module(source).is_ok()
}

/// Whether `source` is a valid Python module once its `IPython` magic lines are left out. Only a
/// line that starts with `%` or `!` is a magic line, so `x = !ls` and `frame?` stay errors, and
/// a continuation line that starts with `%` stays part of its expression.
pub fn parses_python_cells(source: &str) -> bool {
    if parses_python(source) {
        return true;
    }
    if !source.contains(['%', '!']) {
        return false;
    }
    let Ok(parsed) = parse(source, ParseOptions::from(Mode::Ipython)) else {
        return false;
    };
    let mut finder = ExprEscapeFinder { found: false };
    finder.visit_mod(parsed.syntax());
    if finder.found {
        return false;
    }
    parsed
        .tokens()
        .iter()
        .filter(|token| {
            matches!(
                token.kind(),
                TokenKind::IpyEscapeCommand | TokenKind::Question
            )
        })
        .all(|token| {
            let start = token.start().to_usize();
            let line = source[..start].rfind(['\n', '\r']).map_or(0, |end| end + 1);
            source[start..].starts_with(['%', '!']) && source[line..start].trim().is_empty()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_names_its_line_and_column() {
        assert_eq!(parse_python("x = 1\n"), Ok(()));
        assert_eq!(
            parse_python("x = 1\ny = (1,\n"),
            Err("unexpected EOF while parsing at line 3, column 1".to_owned())
        );
    }

    #[test]
    fn modules_that_python_accepts_parse() {
        for source in [
            "",
            "\u{feff}x = 1\n",
            "x = 1",
            "x = 1\r\nif x:\r\n\ty = 2\r\n",
            "def f[T](x: T) -> T: ...\n",
            "type Row = dict[str, int]\n",
            "print(f\"{'a' + f'{1!r:>{2}}'}\")\n",
            "match x:\n    case {'a': [1, *rest]}: pass\n",
            "try:\n    pass\nexcept* ValueError:\n    pass\n",
            "async def f():\n    return [y async for y in g()]\n",
            "naïve = None\n",
        ] {
            assert_eq!(parse_python(source), Ok(()), "{source:?}");
        }
    }

    #[test]
    fn modules_that_python_rejects_do_not_parse() {
        for source in [
            "x = = 1\n",
            "f(\n",
            "if x:\npass\n",
            "  x = 1\n",
            "f() = 1\n",
            "f(a=1, 2)\n",
            "class = None\n",
            "x = 'open\n",
            "%matplotlib inline\n",
        ] {
            assert!(!parses_python(source), "{source:?}");
        }
    }

    #[test]
    fn magic_lines_are_left_out() {
        for source in [
            "%matplotlib inline\nx = 1\n",
            "!pip install pandas==3.0 'x'\nimport pandas\n",
            "%%time\nx = 1\n",
            "if x:\n    %time f()\n",
            "%load_ext autoreload\ny = (a\n% b)\n",
            "# %%\n!ls (\n\n# %%\nx = 1\n",
            "%time it's\nx = 1\r\n!ls\r\n",
        ] {
            assert!(parses_python_cells(source), "{source:?}");
        }
    }

    #[test]
    fn other_lines_must_still_be_python() {
        for source in [
            "%matplotlib inline\nx = = 1\n",
            "x = !ls\n",
            "%matplotlib inline\nx = !ls\n",
            "frame?\n",
            "%matplotlib inline\nframe?\n",
            "?frame\n%time f()\n",
            "y = f(a,\n% b)\n",
            "y = a\n    % b)\n",
            "y = \\\n!ls\n",
            "y = \\\n    %pwd\n",
            "print 'x' % y\n",
        ] {
            assert!(!parses_python_cells(source), "{source:?}");
        }
    }
}
