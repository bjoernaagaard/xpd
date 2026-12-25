//! The tree oracle: [`SyntaxView`] against `tree-sitter-python`, node for node.

use std::fmt;

use ast_grep_core::tree_sitter::LanguageExt;
use ast_grep_language::SupportLang;
use xpd_python::SyntaxView;

/// One node, as either parser sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub depth: u32,
    pub field: String,
    pub kind: String,
    pub start: usize,
    pub end: usize,
    pub named: bool,
    pub extra: bool,
}

impl fmt::Display for Node {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            depth,
            field,
            kind,
            start,
            end,
            ..
        } = self;
        write!(formatter, "{field}:{kind} {start}..{end} at depth {depth}")
    }
}

/// The first place where the two trees of a file differ.
#[derive(Clone, Debug)]
pub struct Difference {
    pub grammar: Option<Node>,
    pub view: Option<Node>,
}

/// What the oracle found in one file.
#[derive(Clone, Debug)]
pub enum Outcome {
    Equal,
    Different(Difference),
    /// One of the parsers rejects the file, so its tree is a guess.
    SyntaxError,
}

/// The nodes that `tree-sitter-python` builds, in source order. `None` after a syntax error.
pub fn grammar_nodes(source: &str) -> Option<Vec<Node>> {
    let document = SupportLang::Python.ast_grep(source);
    let root = document.root();
    let tree = root.get_inner_node();
    if tree.has_error() {
        return None;
    }
    let mut cursor = tree.walk();
    let mut nodes = Vec::new();
    let mut depth = 0;
    'walk: loop {
        let node = cursor.node();
        nodes.push(Node {
            depth,
            field: cursor.field_name().unwrap_or_default().to_string(),
            kind: node.kind().to_string(),
            start: node.start_byte(),
            end: node.end_byte(),
            named: node.is_named(),
            extra: node.is_extra(),
        });
        if cursor.goto_first_child() {
            depth += 1;
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                break 'walk;
            }
            depth -= 1;
        }
    }
    Some(nodes)
}

/// The nodes of a view in the same form.
pub fn view_nodes(view: &SyntaxView) -> Vec<Node> {
    let mut depths = vec![0; view.nodes().len()];
    view.nodes()
        .iter()
        .enumerate()
        .map(|(index, node)| {
            if let Some(parent) = node.parent() {
                depths[index] = depths[parent as usize] + 1;
            }
            Node {
                depth: depths[index],
                field: node.field.name().to_owned(),
                kind: node.kind.name().to_owned(),
                start: node.start as usize,
                end: node.end as usize,
                named: node.is_named(),
                extra: node.is_extra(),
            }
        })
        .collect()
}

/// Compares the two trees of `source`.
pub fn compare(source: &str) -> Outcome {
    let view = SyntaxView::parse(source);
    let Some(grammar) = grammar_nodes(source).filter(|_| view.error_count() == 0) else {
        return Outcome::SyntaxError;
    };
    let view = view_nodes(&view);
    let same = grammar.iter().zip(&view).take_while(|(a, b)| a == b);
    let at = same.count();
    if at == grammar.len() && at == view.len() {
        return Outcome::Equal;
    }
    Outcome::Different(Difference {
        grammar: grammar.get(at).cloned(),
        view: view.get(at).cloned(),
    })
}
