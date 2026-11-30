//! Go and Rust discoverability findings.

use std::collections::HashMap;
use std::path::Path;

use ast_grep_language::SupportLang;

use crate::native_code;
use crate::syntax::{Node, Root};

use super::Kind;
use super::conventions;

/// Whether a Go or Rust source item lives inside test code.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope {
    Production,
    Test,
}

/// Collects discoverability findings from one parsed Go or Rust file.
pub(super) fn findings(
    root: &Root,
    path: &Path,
    language: SupportLang,
    scope: Scope,
) -> Vec<(Kind, usize, String)> {
    let module = root.root();
    let mut found = Vec::new();
    if scope == Scope::Production && conventions::is_vague_module_path(path) {
        found.push((
            Kind::VagueModuleName,
            1,
            "This module's name does not say what it holds. Name it after its contents, and split it when the contents have no single name.".to_owned(),
        ));
    }
    match language {
        SupportLang::Go => go_findings(&module, scope, &mut found),
        SupportLang::Rust => rust_findings(&module, scope, &mut found),
        _ => {}
    }
    found
}

fn go_findings(module: &Node<'_>, scope: Scope, found: &mut Vec<(Kind, usize, String)>) {
    let mut pkg_counts: HashMap<String, usize> = HashMap::new();
    for (_, import_path) in native_code::go_imports(module) {
        *pkg_counts
            .entry(go_default_pkg_name(&import_path))
            .or_default() += 1;
    }
    let fmt_alias = native_code::go_import_alias(module, "fmt");
    let errors_alias = native_code::go_import_alias(module, "errors");

    for item in module.named_children() {
        if scope == Scope::Production
            && item.kind() == "function_declaration"
            && let Some(name_node) = item.field("name")
        {
            let name = name_node.text();
            if name.chars().next().is_some_and(char::is_uppercase)
                && conventions::is_generic_verb_ascii_case_insensitive(&name)
            {
                found.push((
                    Kind::GenericVerbName,
                    name_node.start_pos().line() + 1,
                    format!(
                        "{name} is only a verb, so a search for {name} also finds every other function with that verb. Add what it acts on."
                    ),
                ));
            }
        }
    }

    for node in module.dfs() {
        match node.kind().as_ref() {
            "import_spec" => check_go_import_spec(&node, &pkg_counts, found),
            "call_expression" => {
                check_go_call(&node, fmt_alias.as_deref(), errors_alias.as_deref(), found);
            }
            _ => {}
        }
    }
}

fn check_go_import_spec(
    spec: &Node<'_>,
    pkg_counts: &HashMap<String, usize>,
    found: &mut Vec<(Kind, usize, String)>,
) {
    let (Some(alias_node), Some(path_node)) = (spec.field("name"), spec.field("path")) else {
        return;
    };
    let alias = alias_node.text();
    let line = spec.start_pos().line() + 1;
    if alias == "." {
        found.push((
            Kind::WildcardImport,
            line,
            "Dot-importing a package hides where identifiers come from in plain-text search. Import the package by name instead.".to_owned(),
        ));
        return;
    }
    if alias == "_" {
        return;
    }
    let raw = path_node.text();
    let Some(path) = raw
        .strip_prefix('"')
        .and_then(|text| text.strip_suffix('"'))
    else {
        return;
    };
    let default_name = go_default_pkg_name(path);
    if alias.as_ref() != default_name && pkg_counts.get(&default_name).copied().unwrap_or(0) <= 1 {
        found.push((
            Kind::ImportAlias,
            line,
            format!(
                "Aliasing package `{path}` as `{alias}` splits plain-text searches across two package qualifiers."
            ),
        ));
    }
}

fn go_default_pkg_name(path: &str) -> String {
    let mut parts = path.rsplit('/');
    let last = parts.next().unwrap_or(path);
    let is_major_version = last
        .strip_prefix('v')
        .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|ch| ch.is_ascii_digit()));
    if is_major_version {
        parts.next().unwrap_or(last).to_owned()
    } else {
        last.to_owned()
    }
}

fn check_go_call(
    call: &Node<'_>,
    fmt_alias: Option<&str>,
    errors_alias: Option<&str>,
    found: &mut Vec<(Kind, usize, String)>,
) {
    let Some(func) = call.field("function") else {
        return;
    };
    let (Some(operand), Some(field)) = (func.field("operand"), func.field("field")) else {
        return;
    };
    let receiver = operand.text();
    let method = field.text();
    let Some(args) = call.field("arguments") else {
        return;
    };
    let Some(first) = args.named_children().next() else {
        return;
    };
    if Some(receiver.as_ref()) == fmt_alias && method == "Sprintf" {
        if let Some(format_str) = go_string_literal(&first)
            && conventions::is_interpolated_dotted_key(&format_str, "%")
        {
            found.push((
                Kind::InterpolatedKey,
                first.start_pos().line() + 1,
                "This name is built from parts, so a search for the whole name finds nothing. Write each name out whole.".to_owned(),
            ));
        }
    } else if Some(receiver.as_ref()) == fmt_alias && method == "Errorf" {
        if let Some(format_str) = go_string_literal(&first)
            && format_str.trim_start().starts_with('%')
        {
            found.push((
                Kind::ErrorMessagePrefix,
                first.start_pos().line() + 1,
                "This error message starts with a value, so a line copied from a log does not search back to this call. Start it with fixed words, and put the values after them.".to_owned(),
            ));
        }
    } else if Some(receiver.as_ref()) == errors_alias
        && method == "New"
        && first.kind() == "binary_expression"
        && first.field("operator").is_some_and(|op| op.text() == "+")
        && first
            .field("left")
            .is_some_and(|left| go_string_literal(&left).is_none())
    {
        found.push((
            Kind::ErrorMessagePrefix,
            first.start_pos().line() + 1,
            "This error message starts with a value, so a line copied from a log does not search back to this call. Start it with fixed words, and put the values after them.".to_owned(),
        ));
    }
}

fn go_string_literal(node: &Node<'_>) -> Option<String> {
    let raw = node.text();
    match node.kind().as_ref() {
        "interpreted_string_literal" => raw
            .strip_prefix('"')
            .and_then(|text| text.strip_suffix('"'))
            .map(str::to_owned),
        "raw_string_literal" => raw
            .strip_prefix('`')
            .and_then(|text| text.strip_suffix('`'))
            .map(str::to_owned),
        _ => None,
    }
}

fn rust_findings(module: &Node<'_>, scope: Scope, found: &mut Vec<(Kind, usize, String)>) {
    walk_rust_items(module, scope, found);
    for node in module.dfs() {
        if node.kind() == "macro_invocation" {
            check_rust_macro(&node, found);
        }
    }
}

fn walk_rust_items(container: &Node<'_>, scope: Scope, found: &mut Vec<(Kind, usize, String)>) {
    for item in container.named_children() {
        let item_scope = if scope == Scope::Test
            || is_rust_cfg_test(&item)
            || native_code::rust_has_attribute(&item, "test")
        {
            Scope::Test
        } else {
            Scope::Production
        };
        match item.kind().as_ref() {
            "function_item" if item_scope == Scope::Production => {
                let is_pub = item
                    .named_children()
                    .any(|child| child.kind() == "visibility_modifier" && child.text() == "pub");
                if is_pub
                    && let Some(name_node) = item.field("name")
                    && conventions::is_generic_verb(&name_node.text())
                {
                    let name = name_node.text();
                    found.push((
                        Kind::GenericVerbName,
                        name_node.start_pos().line() + 1,
                        format!(
                            "{name} is only a verb, so a search for {name} also finds every other function with that verb. Add what it acts on."
                        ),
                    ));
                }
            }
            "use_declaration" => check_rust_use(&item, item_scope, found),
            "mod_item" => {
                if let Some(body) = item.field("body") {
                    walk_rust_items(&body, item_scope, found);
                }
            }
            _ => {}
        }
    }
}

fn is_rust_cfg_test(item: &Node<'_>) -> bool {
    let mut previous = item.prev();
    while let Some(node) = previous {
        match node.kind().as_ref() {
            "line_comment" | "block_comment" => {}
            "attribute_item" => {
                let text = node.text();
                if text.contains("cfg(test)") {
                    return true;
                }
            }
            _ => break,
        }
        previous = node.prev();
    }
    false
}

fn check_rust_use(declaration: &Node<'_>, scope: Scope, found: &mut Vec<(Kind, usize, String)>) {
    for node in declaration.dfs() {
        match node.kind().as_ref() {
            "use_wildcard" if scope == Scope::Production => {
                let text = node.text();
                if !text.ends_with("prelude::*") {
                    found.push((
                        Kind::WildcardImport,
                        node.start_pos().line() + 1,
                        format!(
                            "Wildcard import `{text}` hides where symbols come from in plain-text search. Import the names explicitly."
                        ),
                    ));
                }
            }
            "use_as_clause" => {
                let (Some(path), Some(alias)) = (node.field("path"), node.field("alias")) else {
                    continue;
                };
                let alias_text = alias.text();
                let original = path.text();
                let original_name = original.rsplit("::").next().unwrap_or(&original);
                if alias_text != "_" && alias_text.as_ref() != original_name {
                    found.push((
                        Kind::ImportAlias,
                        node.start_pos().line() + 1,
                        format!(
                            "Renaming `{original_name}` to `{alias_text}` on import splits plain-text searches across two names."
                        ),
                    ));
                }
            }
            _ => {}
        }
    }
}

fn check_rust_macro(invocation: &Node<'_>, found: &mut Vec<(Kind, usize, String)>) {
    let Some(macro_node) = invocation.field("macro") else {
        return;
    };
    let macro_name = macro_node.text();
    let short_name = macro_name.rsplit("::").next().unwrap_or(&macro_name);
    let Some(tree) = invocation
        .named_children()
        .find(|child| child.kind() == "token_tree")
    else {
        return;
    };
    let Some(first_str) = tree
        .named_children()
        .find(|child| child.kind() == "string_literal")
        .and_then(|node| {
            rust_string_literal(&node).map(|text| (node.start_pos().line() + 1, text))
        })
    else {
        return;
    };
    let (line, text) = first_str;
    if short_name == "format" && conventions::is_interpolated_dotted_key(&text, "{") {
        found.push((
            Kind::InterpolatedKey,
            line,
            "This name is built from parts, so a search for the whole name finds nothing. Write each name out whole.".to_owned(),
        ));
    } else if matches!(short_name, "bail" | "anyhow" | "format_err" | "panic")
        && text.trim_start().starts_with('{')
    {
        found.push((
            Kind::ErrorMessagePrefix,
            line,
            "This error message starts with a value, so a line copied from a log does not search back to this macro. Start it with fixed words, and put the values after them.".to_owned(),
        ));
    }
}

fn rust_string_literal(node: &Node<'_>) -> Option<String> {
    let raw = node.text();
    raw.strip_prefix('"')
        .and_then(|text| text.strip_suffix('"'))
        .map(str::to_owned)
}
