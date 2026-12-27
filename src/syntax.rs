//! Tree-sitter parsing and lightweight Python AST query helpers shared across analyzers.

use std::collections::HashSet;

use ast_grep_core::AstGrep;
use ast_grep_core::tree_sitter::StrDoc;
use ast_grep_language::SupportLang;

pub(crate) use xpd_python::parses_python_cells;
use xpd_python::{PyNode, SynField, SynKind, SyntaxView, kind_id};

/// A parsed file.
pub(crate) type Root = AstGrep<StrDoc<SupportLang>>;

/// One node of a parsed file.
pub(crate) type Node<'t> = ast_grep_core::Node<'t, StrDoc<SupportLang>>;

/// Parses Python source. A syntax error gives a tree with error nodes, not a failure.
pub(crate) fn parse(src: &str) -> Root {
    parse_as(src, SupportLang::Python)
}

#[cfg(test)]
thread_local! {
    pub(crate) static PYTHON_TREE_SITTER_PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) fn parse_as(src: &str, language: SupportLang) -> Root {
    use ast_grep_core::tree_sitter::LanguageExt;

    #[cfg(test)]
    if language == SupportLang::Python {
        PYTHON_TREE_SITTER_PARSES.set(PYTHON_TREE_SITTER_PARSES.get() + 1);
    }
    language.ast_grep(src)
}

/// The node in the Ruff tree under `root` of the same file that is `node` in the tree-sitter
/// tree. `None` when a syntax error makes the two trees differ there.
pub(crate) fn same_node<'t>(root: PyNode<'t>, node: &Node<'_>) -> Option<PyNode<'t>> {
    root.find(kind_id(&node.kind())?, &node.range())
}

/// The value that a Python `call` node passes for the keyword `name`.
pub(crate) fn keyword_arg<'t>(call: &Node<'t>, name: &str) -> Option<Node<'t>> {
    call.field("arguments")?
        .named_children()
        .filter(|argument| argument.kind() == "keyword_argument")
        .find(|argument| argument.field("name").is_some_and(|key| key.text() == name))?
        .field("value")
}

/// The text of a string literal with no interpolation, without its quotes.
pub(crate) fn python_string_literal(node: &Node<'_>) -> Option<String> {
    if node.kind() != "string" {
        return None;
    }
    let mut text = String::new();
    for part in node.children() {
        match part.kind().as_ref() {
            "string_content" => text.push_str(&part.text()),
            "string_start" | "string_end" => {}
            _ => return None,
        }
    }
    Some(text)
}

/// The number of syntax errors in a parsed file.
pub(crate) fn syntax_errors(root: &Root) -> usize {
    let top = root.root();
    if !top.get_inner_node().has_error() {
        return 0;
    }
    top.dfs()
        .filter(|node| node.is_error() || node.is_missing())
        .count()
}

/// How often Python code imports from a module a name that the same block has imported from it
/// already, in the same statement or in an earlier one.
pub(crate) fn repeated_imports(root: PyNode<'_>) -> usize {
    let mut seen = HashSet::new();
    let mut repeats = 0;
    for import in root
        .dfs()
        .filter(|node| node.kind() == SynKind::ImportFromStatement)
    {
        let block = import.parent().map(|parent| parent.range().start);
        let module = import.field(SynField::ModuleName).map(PyNode::text);
        for name in import.field_children(SynField::Name) {
            if !seen.insert((block, module, name.text())) {
                repeats += 1;
            }
        }
    }
    repeats
}

pub(crate) fn repeated_imports_in_source(src: &str) -> usize {
    repeated_imports(SyntaxView::parse(src).root(src))
}

pub(crate) fn accepts_rewrite_as(language: SupportLang, before: &str, after: &str) -> bool {
    if language == SupportLang::Python {
        accepts_python_rewrite(before, after)
    } else {
        syntax_errors(&parse_as(after, language)) <= syntax_errors(&parse_as(before, language))
    }
}

/// Whether `after` is an accepted Python rewrite of `before`: both parse as Python (`IPython`
/// magic lines aside) and `after` does not introduce additional repeated imports.
pub(crate) fn accepts_python_rewrite(before: &str, after: &str) -> bool {
    parses_python_cells(before)
        && parses_python_cells(after)
        && repeated_imports_in_source(after) <= repeated_imports_in_source(before)
}
