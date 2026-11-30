//! JavaScript and TypeScript discoverability findings.

use std::collections::HashSet;
use std::path::Path;

use crate::javascript;
use crate::syntax::{Node, Root};

use super::Kind;
use super::conventions;

/// Collects discoverability findings from one parsed JavaScript or TypeScript module.
pub(super) fn findings(root: &Root, path: &Path) -> Vec<(Kind, usize, String)> {
    let module = root.root();
    let is_test = javascript::is_test_file(path);
    let mut found = Vec::new();
    if !is_test && conventions::is_vague_module_path(path) {
        found.push((
            Kind::VagueModuleName,
            1,
            "This module's name does not say what it holds. Name it after its contents, and split it when the contents have no single name.".to_owned(),
        ));
    }
    if !is_test {
        generic_verb_exports(&module, &mut found);
    }
    for node in module.dfs() {
        match node.kind().as_ref() {
            "import_specifier" => check_import_alias(&node, &mut found),
            "export_statement" => check_wildcard_reexport(&node, &mut found),
            "template_string" => check_interpolated_key(&node, &mut found),
            "throw_statement" | "new_expression" | "call_expression" => {
                check_error_message_prefix(&node, &mut found);
            }
            _ => {}
        }
    }
    found
}

fn generic_verb_exports(module: &Node<'_>, found: &mut Vec<(Kind, usize, String)>) {
    let mut local_functions = HashSet::new();
    for item in module.named_children() {
        let decl = item.field("declaration").unwrap_or(item);
        collect_function_names(&decl, &mut local_functions);
    }
    for item in module.named_children() {
        if item.kind() != "export_statement" || item.field("source").is_some() {
            continue;
        }
        if let Some(decl) = item.field("declaration") {
            let mut exported = Vec::new();
            collect_function_name_lines(&decl, &mut exported);
            for (name, line) in exported {
                if conventions::is_generic_verb(&name) {
                    found.push((
                        Kind::GenericVerbName,
                        line,
                        format!(
                            "{name} is only a verb, so a search for {name} also finds every other function with that verb. Add what it acts on."
                        ),
                    ));
                }
            }
        }
        for clause in item
            .named_children()
            .filter(|child| child.kind() == "export_clause")
        {
            for specifier in clause.named_children() {
                let Some(local) = specifier.field("name") else {
                    continue;
                };
                if !local_functions.contains(local.text().as_ref()) {
                    continue;
                }
                let public = specifier.field("alias").unwrap_or(local);
                let name = public.text();
                if conventions::is_generic_verb(&name) {
                    found.push((
                        Kind::GenericVerbName,
                        public.start_pos().line() + 1,
                        format!(
                            "{name} is only a verb, so a search for {name} also finds every other function with that verb. Add what it acts on."
                        ),
                    ));
                }
            }
        }
    }
}

fn collect_function_names(node: &Node<'_>, names: &mut HashSet<String>) {
    let mut pairs = Vec::new();
    collect_function_name_lines(node, &mut pairs);
    for (name, _) in pairs {
        names.insert(name);
    }
}

fn collect_function_name_lines(node: &Node<'_>, out: &mut Vec<(String, usize)>) {
    match node.kind().as_ref() {
        "function_declaration" | "generator_function_declaration" => {
            if let Some(name) = node.field("name") {
                out.push((name.text().into_owned(), name.start_pos().line() + 1));
            }
        }
        "lexical_declaration" | "variable_declaration" => {
            for declarator in node.named_children() {
                let (Some(name), Some(value)) =
                    (declarator.field("name"), declarator.field("value"))
                else {
                    continue;
                };
                if name.kind() == "identifier"
                    && matches!(
                        value.kind().as_ref(),
                        "arrow_function" | "function_expression" | "generator_function"
                    )
                {
                    out.push((name.text().into_owned(), name.start_pos().line() + 1));
                }
            }
        }
        _ => {}
    }
}

fn check_import_alias(specifier: &Node<'_>, found: &mut Vec<(Kind, usize, String)>) {
    let (Some(original), Some(alias)) = (specifier.field("name"), specifier.field("alias")) else {
        return;
    };
    let original_text = original.text();
    let alias_text = alias.text();
    if original_text == alias_text || original_text == "default" {
        return;
    }
    found.push((
        Kind::ImportAlias,
        specifier.start_pos().line() + 1,
        format!(
            "Renaming `{original_text}` to `{alias_text}` on import splits plain-text searches across two names."
        ),
    ));
}

fn check_wildcard_reexport(node: &Node<'_>, found: &mut Vec<(Kind, usize, String)>) {
    if node.field("source").is_none() {
        return;
    }
    let has_star = node.children().any(|child| child.text() == "*");
    let has_namespace_alias = node
        .named_children()
        .any(|child| child.kind() == "namespace_export");
    if has_star && !has_namespace_alias {
        found.push((
            Kind::WildcardImport,
            node.start_pos().line() + 1,
            "Wildcard `export *` hides which names this module re-exports from plain-text search. List exported names explicitly.".to_owned(),
        ));
    }
}

fn check_interpolated_key(node: &Node<'_>, found: &mut Vec<(Kind, usize, String)>) {
    let raw = node.text();
    let Some(inner) = raw
        .strip_prefix('`')
        .and_then(|text| text.strip_suffix('`'))
    else {
        return;
    };
    if !inner.contains("${") {
        return;
    }
    if conventions::is_interpolated_dotted_key(inner, "${") {
        found.push((
            Kind::InterpolatedKey,
            node.start_pos().line() + 1,
            "This name is built from parts, so a search for the whole name finds nothing. Write each name out whole.".to_owned(),
        ));
    }
}

fn check_error_message_prefix(node: &Node<'_>, found: &mut Vec<(Kind, usize, String)>) {
    let message = match node.kind().as_ref() {
        "throw_statement" => {
            let Some(expr) = node.named_children().next() else {
                return;
            };
            if matches!(expr.kind().as_ref(), "new_expression" | "call_expression") {
                return;
            }
            expr
        }
        "new_expression" => {
            let Some(ctor) = node.field("constructor") else {
                return;
            };
            if !ctor.text().ends_with("Error") {
                return;
            }
            let Some(first) = javascript::call_arguments(node).next() else {
                return;
            };
            first
        }
        "call_expression" => {
            let Some(func) = node.field("function") else {
                return;
            };
            if !func.text().ends_with("Error") {
                return;
            }
            let Some(first) = javascript::call_arguments(node).next() else {
                return;
            };
            first
        }
        _ => return,
    };
    if starts_with_dynamic_value(&message) {
        found.push((
            Kind::ErrorMessagePrefix,
            message.start_pos().line() + 1,
            "This error message starts with a value, so a line copied from a log does not search back to this throw. Start it with fixed words, and put the values after them.".to_owned(),
        ));
    }
}

fn starts_with_dynamic_value(expr: &Node<'_>) -> bool {
    match expr.kind().as_ref() {
        "template_string" => {
            let raw = expr.text();
            raw.strip_prefix('`')
                .is_some_and(|inner| inner.trim_start().starts_with("${"))
        }
        "binary_expression" => {
            expr.children().any(|child| child.text() == "+")
                && expr
                    .field("left")
                    .is_some_and(|left| left.kind() != "string" && left.kind() != "template_string")
        }
        _ => false,
    }
}
