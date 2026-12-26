//! New code around code that the file has already.

use xpd_python::{PyNode, SynKind};

use crate::edit::line_indent;

/// Writes new code and copies old code into it byte for byte, so that the comments, quotes and
/// layout of what a fix keeps stay as they are.
#[derive(Debug, Clone, Default)]
#[must_use]
pub struct Render {
    out: String,
}

/// Whether `node` keeps its meaning next to any operator, call or attribute without parentheses.
fn is_atom(node: PyNode<'_>) -> bool {
    matches!(
        node.kind(),
        SynKind::Attribute
            | SynKind::Call
            | SynKind::Dictionary
            | SynKind::DictionaryComprehension
            | SynKind::Ellipsis
            | SynKind::False
            | SynKind::Float
            | SynKind::GeneratorExpression
            | SynKind::Identifier
            | SynKind::List
            | SynKind::ListComprehension
            | SynKind::NoneLiteral
            | SynKind::ParenthesizedExpression
            | SynKind::Set
            | SynKind::SetComprehension
            | SynKind::String
            | SynKind::Subscript
            | SynKind::True
            | SynKind::Tuple
    )
}

impl Render {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn text(mut self, code: &str) -> Self {
        self.out.push_str(code);
        self
    }

    /// Copies `node`.
    pub fn copy(self, node: PyNode<'_>) -> Self {
        self.text(node.text())
    }

    /// Copies `node` as an operand, in parentheses when an operator beside it could split it.
    pub fn operand(self, node: PyNode<'_>) -> Self {
        if is_atom(node) {
            self.copy(node)
        } else {
            self.text("(").copy(node).text(")")
        }
    }

    /// Copies `nodes` with `separator` between them.
    pub fn join<'t>(self, nodes: impl IntoIterator<Item = PyNode<'t>>, separator: &str) -> Self {
        let mut first = true;
        nodes.into_iter().fold(self, |mut render, node| {
            if !first {
                render = render.text(separator);
            }
            first = false;
            render.copy(node)
        })
    }

    /// Copies the lines of `node` and moves the ones after the first from the indent that `node`
    /// has now to `indent`.
    pub fn copy_at_indent(mut self, node: PyNode<'_>, indent: &str) -> Self {
        let old = line_indent(node.source(), node.range().start);
        for (index, line) in node.text().split('\n').enumerate() {
            if index > 0 {
                self.out.push('\n');
            }
            match line.strip_prefix(old) {
                Some(rest) if index > 0 && !rest.trim().is_empty() => {
                    self.out.push_str(indent);
                    self.out.push_str(rest);
                }
                _ => self.out.push_str(line),
            }
        }
        self
    }

    pub fn finish(self) -> String {
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xpd_python::{SynField, SyntaxView};

    #[test]
    fn kept_code_keeps_its_comments_and_its_meaning() {
        let source = "f(a + b, [\n    1,  # one\n], c.d)\n";
        let view = SyntaxView::parse(source);
        let call = (view.root(source).dfs())
            .find(|node| node.kind() == SynKind::Call)
            .unwrap();
        let items: Vec<_> = (call.field(SynField::Arguments).unwrap())
            .named_children()
            .collect();
        let written = Render::new()
            .operand(items[0])
            .text(" * ")
            .operand(items[2])
            .text(" - g(")
            .join(items[1..].iter().copied(), ", ")
            .text(")")
            .finish();
        assert_eq!(written, "(a + b) * c.d - g([\n    1,  # one\n], c.d)");
    }

    #[test]
    fn moved_lines_change_their_indent() {
        let source = "if x:\n    for y in z:\n        # note\n\n        f(y)\n";
        let view = SyntaxView::parse(source);
        let body = (view.root(source).dfs())
            .find(|node| node.kind() == SynKind::ForStatement)
            .unwrap();
        assert_eq!(
            Render::new().copy_at_indent(body, "").finish(),
            "for y in z:\n    # note\n\n    f(y)"
        );
    }
}
