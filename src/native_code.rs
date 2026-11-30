//! Syntax shared by Go and Rust code-quality surveys.

use std::path::Path;

use ast_grep_language::SupportLang;

use crate::syntax::Node;

/// Identifies the Go and Rust source parsers.
pub(crate) fn is_go_rust(language: SupportLang) -> bool {
    matches!(language, SupportLang::Go | SupportLang::Rust)
}

/// Identifies Go files built only by the test runner.
pub(crate) fn is_go_test(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.ends_with("_test.go"))
}

/// Reads the local import alias and package path from each Go import spec.
pub(crate) fn go_imports(module: &Node<'_>) -> impl Iterator<Item = (Option<String>, String)> {
    module
        .named_children()
        .filter(|node| node.kind() == "import_declaration")
        .flat_map(|declaration| {
            declaration
                .dfs()
                .filter(|node| node.kind() == "import_spec")
                .collect::<Vec<_>>()
        })
        .filter_map(|node| {
            let path = node.field("path")?;
            let raw = path.text();
            let quote = raw.chars().next()?;
            let path = raw.strip_prefix(quote)?.strip_suffix(quote)?;
            Some((
                node.field("name").map(|name| name.text().into_owned()),
                path.to_owned(),
            ))
        })
}

/// Resolves the file-local qualifier for a Go standard-library package.
pub(crate) fn go_import_alias(module: &Node<'_>, package: &str) -> Option<String> {
    go_imports(module)
        .find(|(_, path)| path == package)
        .map(|(alias, _)| alias.unwrap_or_else(|| package.to_owned()))
        .filter(|alias| !matches!(alias.as_str(), "." | "_"))
}

/// Identifies a Go function scope, including methods and literals.
pub(crate) fn go_function(node: &Node<'_>) -> bool {
    matches!(
        node.kind().as_ref(),
        "function_declaration" | "method_declaration" | "func_literal"
    )
}

/// Identifies a Rust function or closure scope.
pub(crate) fn rust_function(node: &Node<'_>) -> bool {
    matches!(node.kind().as_ref(), "function_item" | "closure_expression")
}

/// Matches an outer Rust attribute attached to an item.
pub(crate) fn rust_has_attribute(item: &Node<'_>, name: &str) -> bool {
    let mut previous = item.prev();
    while let Some(node) = previous {
        match node.kind().as_ref() {
            "line_comment" | "block_comment" => {}
            "attribute_item" => {
                if node
                    .named_children()
                    .next()
                    .and_then(|attr| attr.named_children().next())
                    .is_some_and(|attribute| attribute.text() == name)
                {
                    return true;
                }
            }
            _ => break,
        }
        previous = node.prev();
    }
    false
}

/// Returns the receiver and member node of a Rust method call.
pub(crate) fn rust_call_method<'t>(call: &Node<'t>) -> Option<Node<'t>> {
    if call.kind() != "call_expression" {
        return None;
    }
    let function = call.field("function")?;
    let method = if function.kind() == "generic_function" {
        function.field("function")?
    } else {
        function
    };
    (method.kind() == "field_expression").then_some(method)
}

/// Visits named Rust imports until the callback returns true.
pub(crate) fn rust_use_bindings(
    node: &Node<'_>,
    prefix: &str,
    matches: &mut impl FnMut(&str, &str) -> bool,
) -> bool {
    match node.kind().as_ref() {
        "use_list" => node
            .named_children()
            .any(|item| rust_use_bindings(&item, prefix, matches)),
        "scoped_use_list" => {
            let qualifier = node
                .field("path")
                .map_or_else(String::new, |path| rust_join_path(prefix, &path.text()));
            node.field("list")
                .is_some_and(|list| rust_use_bindings(&list, &qualifier, matches))
        }
        "use_as_clause" => {
            let (Some(path), Some(alias)) = (node.field("path"), node.field("alias")) else {
                return false;
            };
            matches(&rust_join_path(prefix, &path.text()), &alias.text())
        }
        "identifier" | "scoped_identifier" | "self" => {
            let path = rust_join_path(prefix, &node.text());
            let name = path.rsplit("::").next().unwrap_or(&path);
            matches(&path, name)
        }
        _ => false,
    }
}

fn rust_join_path(prefix: &str, suffix: &str) -> String {
    let suffix = suffix.trim_start_matches("::");
    match (prefix, suffix) {
        (prefix, "self") => prefix.to_owned(),
        ("", suffix) => suffix.to_owned(),
        (prefix, suffix) => format!("{prefix}::{suffix}"),
    }
}
