//! The compiled form of `fix`, `transform` and `rewriters`.

use crate::program::{CaptureId, OpId, RegexId, Stop};

/// What a metavariable in a template stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Variable {
    /// The node of `$NAME`.
    One(CaptureId),
    /// The nodes of `$$$NAME`.
    Many(CaptureId),
    /// The text that the [`Transform`] of this name makes.
    Made(CaptureId),
}

/// Code with metavariables.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Template {
    /// The text before the first metavariable.
    pub head: String,
    pub parts: Vec<TemplatePart>,
}

/// A metavariable of a [`Template`] and the text up to the next one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplatePart {
    pub variable: Variable,
    /// How far the line of the metavariable is indented in the template.
    pub indent: u32,
    pub tail: String,
}

/// A new metavariable that is made from another one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transform {
    pub name: CaptureId,
    pub source: Variable,
    pub change: TextChange,
}

/// How a [`Transform`] changes its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextChange {
    /// Writes `by`, which can name groups such as `$1`, over every match of `pattern`.
    Replace { pattern: RegexId, by: String },
    /// Keeps the characters from `start` to `end`. A negative number counts from the end.
    Substring {
        start: Option<i32>,
        end: Option<i32>,
    },
    /// Splits the text into words and joins them in another way. Without `separators`, every
    /// [`Separator`] counts.
    Convert {
        case: LetterCase,
        separators: Option<Vec<Separator>>,
    },
    /// Applies the first of the `rewriters` that matches to each node in the source, by position
    /// in [`RuleDocument::rewriters`](crate::RuleDocument::rewriters). With `join`, only the
    /// rewritten nodes stay, with this text between them.
    Rewrite {
        rewriters: Vec<u32>,
        join: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LetterCase {
    Lower,
    Upper,
    Capitalize,
    Camel,
    Snake,
    Kebab,
    Pascal,
}

/// Where one word ends and the next one starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Separator {
    CaseChange,
    Dash,
    Dot,
    Slash,
    Space,
    Underscore,
}

/// Moves one end of a fix to the nearest sibling that passes `then`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Expansion {
    pub then: OpId,
    pub stop: Stop,
}

/// How a rule rewrites the code that it matches.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TemplateFix {
    pub template: Template,
    /// Each one comes after those that it reads.
    pub transforms: Vec<Transform>,
    pub expand_start: Option<Expansion>,
    pub expand_end: Option<Expansion>,
}

/// A small rule that [`TextChange::Rewrite`] applies inside a metavariable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rewriter {
    pub matcher: OpId,
    pub fix: TemplateFix,
}

/// How far back [`last_indent`] looks.
const LOOKBACK: usize = 512;

/// The number of spaces that the last line of `text` starts with, or 0 when the line is long.
pub fn last_indent(text: &str) -> u32 {
    let bytes = text.as_bytes();
    let near = &bytes[bytes.len().saturating_sub(LOOKBACK)..];
    let line = near.iter().rposition(|byte| *byte == b'\n');
    if line.is_none() && near.len() < bytes.len() {
        return 0;
    }
    let line = &near[line.map_or(0, |newline| newline + 1)..];
    let spaces = line.iter().take_while(|byte| **byte == b' ').count();
    u32::try_from(spaces).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_indent_belongs_to_the_last_line() {
        assert_eq!(last_indent("with a:\n    b = "), 4);
        assert_eq!(last_indent("  "), 2);
        assert_eq!(last_indent("a = "), 0);
        assert_eq!(last_indent(&format!("  {}", "a".repeat(LOOKBACK))), 0);
    }
}
