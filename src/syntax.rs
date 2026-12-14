//! Tree-sitter parsing and lightweight Python AST query helpers shared across analyzers.

use std::collections::HashSet;

use ast_grep_core::AstGrep;
use ast_grep_core::tree_sitter::StrDoc;
use ast_grep_language::SupportLang;

/// A parsed file.
pub(crate) type Root = AstGrep<StrDoc<SupportLang>>;

/// One node of a parsed file.
pub(crate) type Node<'t> = ast_grep_core::Node<'t, StrDoc<SupportLang>>;

/// Parses Python source. A syntax error gives a tree with error nodes, not a failure.
pub(crate) fn parse(src: &str) -> Root {
    parse_as(src, SupportLang::Python)
}

/// Parses source of `language`.
pub(crate) fn parse_as(src: &str, language: SupportLang) -> Root {
    use ast_grep_core::tree_sitter::LanguageExt;

    language.ast_grep(src)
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

/// `IPython` magic lines are valid between cell markers. Mask only line-leading syntax errors
/// so that a continuation such as `% b)` is preserved.
pub(crate) fn parses_python_cells(code: &str) -> bool {
    let parses = |source: &str| libcst_native::parse_module(source, None).is_ok();
    if parses(code) {
        return true;
    }
    if !code.contains('%') && !code.contains('!') {
        return false;
    }
    let root = parse(code);
    let mut hidden = code.to_owned();
    let mut changed = false;
    for error in root
        .root()
        .dfs()
        .filter(|node| node.is_error() || node.is_missing())
    {
        let at = error.range().start;
        let line = code[..at].rfind('\n').map_or(0, |end| end + 1);
        let indent = code[line..at].chars().all(|c| matches!(c, ' ' | '\t'));
        if indent && (code[at..].starts_with('%') || code[at..].starts_with('!')) {
            hidden.replace_range(at..=at, "#");
            changed = true;
        }
    }
    changed && parses(&hidden)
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
pub(crate) fn repeated_imports(root: &Root) -> usize {
    let mut seen = HashSet::new();
    let mut repeats = 0;
    for import in root.root().dfs() {
        if import.kind() != "import_from_statement" {
            continue;
        }
        let block = import.parent().map(|parent| parent.range().start);
        let module = import
            .field("module_name")
            .map(|module| module.text().into_owned());
        for name in import.field_children("name") {
            if !seen.insert((block, module.clone(), name.text().into_owned())) {
                repeats += 1;
            }
        }
    }
    repeats
}

/// Whether `after` is an accepted rewrite of `before` for `language`.
pub(crate) fn accepts_rewrite_as(language: SupportLang, before: &str, after: &str) -> bool {
    if language == SupportLang::Python {
        accepts_python_rewrite(before, after)
    } else {
        syntax_errors(&parse_as(after, language)) <= syntax_errors(&parse_as(before, language))
    }
}

/// Whether `after` is an accepted Python rewrite of `before`: libcst parses both (with `IPython`
/// magic lines masked) and `after` does not introduce additional repeated imports.
pub(crate) fn accepts_python_rewrite(before: &str, after: &str) -> bool {
    parses_python_cells(before)
        && parses_python_cells(after)
        && repeated_imports(&parse(after)) <= repeated_imports(&parse(before))
}
