//! A node of a [`SyntaxView`] that knows its source, so that code can walk from it.

use std::fmt;
use std::iter::successors;
use std::ops::Range;

use super::{SynField, SynKind, SyntaxNode, SyntaxView, offset};

/// One node of a Python file. It is a position in a [`SyntaxView`], so a copy costs nothing and
/// two of them are equal when they stand for the same node.
#[must_use]
#[derive(Clone, Copy)]
pub struct PyNode<'t> {
    view: &'t SyntaxView,
    source: &'t str,
    index: u32,
}

impl PartialEq for PyNode<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index && std::ptr::eq(self.view, other.view)
    }
}

impl Eq for PyNode<'_> {}

impl fmt::Debug for PyNode<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}@{:?}", self.kind().name(), self.range())
    }
}

impl SyntaxView {
    /// The module node. `source` must be the text that the view was built from.
    pub fn root<'t>(&'t self, source: &'t str) -> PyNode<'t> {
        PyNode {
            view: self,
            source,
            index: Self::ROOT,
        }
    }
}

impl<'t> PyNode<'t> {
    fn at(self, index: u32) -> Self {
        Self { index, ..self }
    }

    fn row(self) -> &'t SyntaxNode {
        self.view.node(self.index)
    }

    /// The place of the node in its view, which no other node of the file has.
    pub fn index(self) -> u32 {
        self.index
    }

    /// The module node of the file.
    pub fn root(self) -> Self {
        self.at(SyntaxView::ROOT)
    }

    /// The text of the whole file.
    pub fn source(self) -> &'t str {
        self.source
    }

    /// How many syntax errors the file has.
    pub fn error_count(self) -> usize {
        self.view.error_count()
    }

    pub fn kind(self) -> SynKind {
        self.row().kind
    }

    pub fn is_named(self) -> bool {
        self.row().is_named()
    }

    pub fn is_leaf(self) -> bool {
        self.row().child_count == 0
    }

    pub fn text(self) -> &'t str {
        self.view.text(self.index, self.source)
    }

    /// The bytes of the source that the node covers.
    pub fn range(self) -> Range<usize> {
        let row = self.row();
        row.start as usize..row.end as usize
    }

    /// The line of the first byte, from 1.
    pub fn line(self) -> usize {
        self.view.line_of(self.row().start) + 1
    }

    /// The line of the end, from 1.
    pub fn end_line(self) -> usize {
        self.view.line_of(self.row().end) + 1
    }

    pub fn parent(self) -> Option<Self> {
        self.row().parent().map(|index| self.at(index))
    }

    /// The nodes around this one, from the inside out.
    pub fn ancestors(self) -> impl Iterator<Item = Self> {
        successors(self.parent(), |node| node.parent())
    }

    pub fn children(self) -> impl Iterator<Item = Self> {
        (self.view.children(self.index)).map(move |index| self.at(index))
    }

    /// The children without punctuation and keywords.
    pub fn named_children(self) -> impl Iterator<Item = Self> {
        self.children().filter(|child| child.is_named())
    }

    pub fn child(self, position: usize) -> Option<Self> {
        self.children().nth(position)
    }

    /// The first child with the role `field`.
    pub fn field(self, field: SynField) -> Option<Self> {
        self.field_children(field).next()
    }

    pub fn field_children(self, field: SynField) -> impl Iterator<Item = Self> {
        (self.children()).filter(move |child| child.row().field == field)
    }

    /// Whether this is a child of its parent with the role `field`.
    pub fn is_field(self, field: SynField) -> bool {
        self.row().field == field
    }

    /// The sibling right after this node.
    pub fn next(self) -> Option<Self> {
        (self.view.next_sibling(self.index)).map(|index| self.at(index))
    }

    /// The sibling right before this node.
    pub fn prev(self) -> Option<Self> {
        self.row().previous_sibling().map(|index| self.at(index))
    }

    /// The siblings after this node, nearest first.
    pub fn next_all(self) -> impl Iterator<Item = Self> {
        successors(self.next(), |node| node.next())
    }

    /// The siblings before this node, nearest first.
    pub fn prev_all(self) -> impl Iterator<Item = Self> {
        successors(self.prev(), |node| node.prev())
    }

    /// This node and everything below it, each node before its children.
    pub fn dfs(self) -> impl Iterator<Item = Self> {
        (self.index..self.row().after).map(move |index| self.at(index))
    }

    /// Whether `other` is this node or stands below it.
    pub fn holds(self, other: Self) -> bool {
        (self.index..self.row().after).contains(&other.index)
    }

    /// The node of `kind` that covers exactly `range`.
    pub fn find(self, kind: SynKind, range: &Range<usize>) -> Option<Self> {
        self.spanning(range).find(|node| node.kind() == kind)
    }

    /// The nodes of the file that start inside `range`, each before its children.
    pub fn within(self, range: &Range<usize>) -> impl Iterator<Item = Self> {
        let rows = self.view.nodes();
        let first = rows.partition_point(|row| (row.start as usize) < range.start);
        let end = range.end;
        (first..rows.len())
            .map(move |index| self.at(offset(index)))
            .take_while(move |node| node.range().start < end)
    }

    /// The nodes of the file that cover exactly `range`, from the outside in.
    pub fn spanning(self, range: &Range<usize>) -> impl Iterator<Item = Self> {
        let rows = self.view.nodes();
        let first = rows.partition_point(|row| (row.start as usize) < range.start);
        (first..rows.len())
            .map(move |index| self.at(offset(index)))
            .take_while(|node| node.range().start == range.start)
            .filter(|node| node.range() == *range)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = "def f(a, *, b=1):\n    x = a.b(b)\n    return x\n";

    #[test]
    fn a_node_reaches_the_nodes_around_it() {
        let view = SyntaxView::parse(SOURCE);
        let root = view.root(SOURCE);
        let call = root
            .dfs()
            .find(|node| node.kind() == SynKind::Call)
            .unwrap();
        assert_eq!(call.text(), "a.b(b)");
        assert_eq!((call.line(), call.end_line()), (2, 2));
        let function = call.field(SynField::Function).unwrap();
        assert!(function.is_field(SynField::Function));
        assert_eq!(function.parent(), Some(call));
        assert_eq!(function.next().map(PyNode::text), Some("(b)"));
        assert_eq!(function.next().and_then(PyNode::prev), Some(function));
        let around: Vec<_> = call.ancestors().map(PyNode::kind).collect();
        assert_eq!(
            around,
            [
                SynKind::Assignment,
                SynKind::ExpressionStatement,
                SynKind::Block,
                SynKind::FunctionDefinition,
                SynKind::Module,
            ]
        );
        assert!(root.holds(call) && !call.holds(root));
        assert_eq!(call.root(), root);
    }

    #[test]
    fn a_kind_tells_nodes_with_one_range_apart() {
        let view = SyntaxView::parse(SOURCE);
        let root = view.root(SOURCE);
        let at = SOURCE.find("x = a").unwrap();
        let range = at..at + "x = a.b(b)".len();
        for kind in [SynKind::ExpressionStatement, SynKind::Assignment] {
            assert_eq!(root.find(kind, &range).map(PyNode::kind), Some(kind));
        }
        assert_eq!(root.find(SynKind::Call, &range), None);
        let kinds: Vec<_> = root.spanning(&range).map(PyNode::kind).collect();
        assert_eq!(kinds, [SynKind::ExpressionStatement, SynKind::Assignment]);
    }

    #[test]
    fn siblings_come_nearest_first() {
        let view = SyntaxView::parse(SOURCE);
        let parameters = (view.root(SOURCE).dfs())
            .find(|node| node.kind() == SynKind::Parameters)
            .unwrap();
        let names: Vec<_> = parameters.named_children().map(PyNode::text).collect();
        assert_eq!(names, ["a", "*", "b=1"]);
        let last = parameters.child(5).unwrap();
        assert_eq!(last.text(), "b=1");
        let before: Vec<_> = last.prev_all().map(PyNode::text).collect();
        assert_eq!(before, [",", "*", ",", "a", "("]);
        assert_eq!(last.next_all().map(PyNode::text).collect::<Vec<_>>(), [")"]);
    }
}
