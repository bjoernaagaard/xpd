//! The concrete syntax tree that rules match.
//!
//! [`SyntaxView`] holds the nodes that `tree-sitter-python` builds for a file, with the same kinds,
//! fields and ranges, but it comes from the parser of Ruff. So one parse serves rules, ty and
//! everything else. A few rare spellings still differ, because the grammar misreads them: it takes
//! `type(x).y = z` for a type alias, it binds the star of `*a.b, c = d` to `a`, and it puts the
//! keyword of `case A(b=B() as c)` inside the `as` pattern. After a syntax
//! error both trees are guesses, so they differ there too.

mod build;
mod kinds;
mod node;
#[cfg(test)]
mod tests;

pub use kinds::{SynField, SynKind, field_id, kind_id};
pub use node::PyNode;

use ruff_python_ast::ModModule;
use ruff_python_parser::Parsed;

const NAMED: u8 = 1;
const EXTRA: u8 = 2;
const HAS_NAMED: u8 = 4;
const NO_NODE: u32 = u32::MAX;

/// A byte offset or a node index. Ruff rejects sources that do not fit in 32 bits.
fn offset(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

/// One node of a [`SyntaxView`].
#[derive(Clone, Copy, Debug)]
pub struct SyntaxNode {
    pub kind: SynKind,
    /// The role of the node in its parent.
    pub field: SynField,
    flags: u8,
    /// The byte offsets of the node in the source.
    pub start: u32,
    pub end: u32,
    parent: u32,
    /// The index after the last descendant.
    pub after: u32,
    previous: u32,
    pub child_count: u32,
}

impl SyntaxNode {
    pub fn is_named(&self) -> bool {
        self.flags & NAMED != 0
    }

    /// Whether the node is a comment or a line continuation.
    pub fn is_extra(&self) -> bool {
        self.flags & EXTRA != 0
    }

    /// Whether a child of the node has a named kind.
    pub fn has_named_child(&self) -> bool {
        self.flags & HAS_NAMED != 0
    }

    pub fn parent(&self) -> Option<u32> {
        (self.parent != NO_NODE).then_some(self.parent)
    }

    pub fn previous_sibling(&self) -> Option<u32> {
        (self.previous != NO_NODE).then_some(self.previous)
    }

    pub fn len(&self) -> usize {
        (self.end - self.start) as usize
    }

    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }
}

/// The nodes of one Python file in source order, each before its children. A node is an index.
#[derive(Clone, Debug)]
pub struct SyntaxView {
    nodes: Vec<SyntaxNode>,
    /// Where each line starts.
    lines: Vec<u32>,
    error_count: usize,
}

impl SyntaxView {
    /// The index of the module node.
    pub const ROOT: u32 = 0;

    /// Parses `source`. After a syntax error the view holds what the parser could recover.
    pub fn parse(source: &str) -> Self {
        build::build(source)
    }

    /// The view of a module that is already parsed. `parsed` must come from `source`.
    pub fn from_parsed(source: &str, parsed: &Parsed<ModModule>) -> Self {
        build::build_from(source, parsed)
    }

    /// Every node. The module comes first.
    pub fn nodes(&self) -> &[SyntaxNode] {
        &self.nodes
    }

    pub fn node(&self, index: u32) -> &SyntaxNode {
        &self.nodes[index as usize]
    }

    /// How many syntax errors the parser reported.
    pub fn error_count(&self) -> usize {
        self.error_count
    }

    pub fn next_sibling(&self, index: u32) -> Option<u32> {
        let node = self.node(index);
        let parent = self.node(node.parent()?);
        (node.after < parent.after).then_some(node.after)
    }

    pub fn children(&self, index: u32) -> Children<'_> {
        Children {
            view: self,
            next: index + 1,
            left: self.node(index).child_count,
        }
    }

    /// The zero-based line of a byte offset.
    pub fn line_of(&self, at: u32) -> usize {
        self.lines.partition_point(|start| *start <= at) - 1
    }

    /// The text of a node. `source` must be the text that the view was built from.
    pub fn text<'s>(&self, index: u32, source: &'s str) -> &'s str {
        let node = self.node(index);
        source
            .get(node.start as usize..node.end as usize)
            .unwrap_or_default()
    }
}

/// The children of one node, in source order.
#[derive(Clone, Debug)]
pub struct Children<'v> {
    view: &'v SyntaxView,
    next: u32,
    left: u32,
}

impl Iterator for Children<'_> {
    type Item = u32;

    fn next(&mut self) -> Option<u32> {
        self.left = self.left.checked_sub(1)?;
        let child = self.next;
        self.next = self.view.node(child).after;
        Some(child)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.left as usize, Some(self.left as usize))
    }
}

impl ExactSizeIterator for Children<'_> {}
