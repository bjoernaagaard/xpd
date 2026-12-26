//! Edits around one statement.

use ruff_diagnostics::Edit;
use xpd_python::{PyNode, SynKind};

use crate::edit::{delete, insert, line_indent, line_start, replace};
use crate::scope::{accepts_new_names, enclosing_scope, in_comprehension};

/// A statement of a block or of the module.
#[derive(Debug, Clone, Copy)]
pub struct StmtEditor<'t> {
    statement: PyNode<'t>,
}

fn is_body(node: PyNode<'_>) -> bool {
    matches!(node.kind(), SynKind::Block | SynKind::Module)
}

impl<'t> StmtEditor<'t> {
    /// `None` when `statement` is not directly in a block or in the module.
    pub fn new(statement: PyNode<'t>) -> Option<Self> {
        statement
            .parent()
            .is_some_and(is_body)
            .then_some(Self { statement })
    }

    /// The nearest statement that holds `node`.
    pub fn around(node: PyNode<'t>) -> Option<Self> {
        (std::iter::once(node).chain(node.ancestors())).find_map(Self::new)
    }

    pub fn statement(self) -> PyNode<'t> {
        self.statement
    }

    fn source(self) -> &'t str {
        self.statement.source()
    }

    /// The spaces and tabs before the statement.
    pub fn indent(self) -> &'t str {
        line_indent(self.source(), self.statement.range().start)
    }

    fn indented(self, code: &str) -> String {
        code.replace('\n', &format!("\n{}", self.indent()))
    }

    /// Adds the statements `code`, which start at the margin, before this one.
    pub fn insert_before(self, code: &str) -> Edit {
        let at = self.statement.range().start;
        insert(at, format!("{}\n{}", self.indented(code), self.indent()))
    }

    /// Adds the statements `code`, which start at the margin, on the lines after this one.
    pub fn insert_after(self, code: &str) -> Edit {
        let source = self.source();
        let end = self.statement.range().end;
        let line_end = source[end..]
            .find('\n')
            .map_or(source.len(), |newline| end + newline);
        let code = self.indented(code);
        insert(line_end, format!("\n{}{code}", self.indent()))
    }

    /// Writes the statements `code`, which start at the margin, in place of this one.
    pub fn replace(self, code: &str) -> Edit {
        replace(self.statement.range(), self.indented(code))
    }

    /// Takes the statement out with its line and the comment at its end, or leaves `pass` when its
    /// block has nothing else.
    /// A [`WorkspaceFix`](crate::WorkspaceFix) that only does this needs a
    /// [`Consent`](crate::Consent).
    pub fn remove(self) -> Edit {
        let range = self.statement.range();
        let alone = self.statement.parent().is_some_and(|body| {
            let mut others = body
                .named_children()
                .filter(|node| node.kind() != SynKind::Comment);
            body.kind() == SynKind::Block && others.all(|node| node == self.statement)
        });
        if alone {
            return replace(range, "pass");
        }
        let source = self.source();
        let start = line_start(source, range.start);
        let line_end = source[range.end..]
            .find('\n')
            .map_or(source.len(), |newline| range.end + newline + 1);
        let rest = source[range.end..line_end].trim();
        let owns_line = source[start..range.start].trim().is_empty()
            && (rest.is_empty() || rest.starts_with('#'));
        if owns_line {
            delete(start..line_end)
        } else {
            delete(range)
        }
    }

    /// Gives the value of `expression` the name `name` in a statement of its own, and reads the
    /// name where the value was. `None` when the value may change or runs more than once.
    pub fn hoist(self, expression: PyNode<'t>, name: &str) -> Option<[Edit; 2]> {
        let has_effect = expression.dfs().any(|node| {
            matches!(
                node.kind(),
                SynKind::Lambda
                    | SynKind::NamedExpression
                    | SynKind::Yield
                    | SynKind::Await
                    | SynKind::Comment
            )
        });
        let in_lambda = (expression.ancestors())
            .take_while(|around| *around != self.statement)
            .any(|around| around.kind() == SynKind::Lambda);
        let scope = enclosing_scope(self.statement);
        if has_effect
            || in_comprehension(expression, self.statement)
            || in_lambda
            || !accepts_new_names(scope)
            || !self.indent().bytes().all(|byte| byte == b' ')
        {
            return None;
        }
        let binding = format!("{name} = {}\n{}", expression.text(), self.indent());
        Some([
            insert(self.statement.range().start, binding),
            replace(expression.range(), name),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::splice;
    use xpd_python::SyntaxView;

    const SOURCE: &str = "def f(x):\n    y = g(x)  # note\n    return [h(i) for i in y]\n";

    fn edited(name: &str, edit: impl Fn(StmtEditor<'_>, PyNode<'_>) -> Vec<Edit>) -> String {
        let view = SyntaxView::parse(SOURCE);
        let node = (view.root(SOURCE).dfs())
            .find(|node| node.text() == name)
            .unwrap();
        splice(SOURCE, &edit(StmtEditor::around(node).unwrap(), node))
    }

    #[test]
    fn new_statements_take_the_indent_of_their_neighbor() {
        assert_eq!(
            edited("g(x)", |around, _| vec![
                around.insert_before("if x:\n    a()")
            ]),
            SOURCE.replace("    y =", "    if x:\n        a()\n    y =")
        );
        assert_eq!(
            edited("g(x)", |around, _| vec![around.insert_after("a()")]),
            SOURCE.replace("note\n", "note\n    a()\n")
        );
        assert_eq!(
            edited("g(x)", |around, _| vec![around.replace("a()\nb()")]),
            SOURCE.replace("y = g(x)", "a()\n    b()")
        );
    }

    #[test]
    fn a_removed_statement_leaves_a_valid_block() {
        assert_eq!(
            edited("[h(i) for i in y]", |around, _| vec![around.remove()]),
            "def f(x):\n    y = g(x)  # note\n"
        );
        let source = "if x:\n    y()\n";
        let view = SyntaxView::parse(source);
        let call = (view.root(source).dfs())
            .find(|node| node.kind() == SynKind::Call)
            .unwrap();
        let removed = StmtEditor::around(call).unwrap().remove();
        assert_eq!(splice(source, [&removed]), "if x:\n    pass\n");
    }

    #[test]
    fn a_value_gets_a_name_only_when_it_runs_once() {
        let hoisted = |name: &str| {
            edited(name, |around, node| {
                around.hoist(node, "v").map(Vec::from).unwrap_or_default()
            })
        };
        assert_eq!(
            hoisted("g(x)"),
            SOURCE.replace("y = g(x)", "v = g(x)\n    y = v")
        );
        assert_eq!(hoisted("h(i)"), SOURCE);
    }
}
