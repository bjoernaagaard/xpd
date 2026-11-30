//! Public declaration names from Go packages and Rust modules.

use std::path::Path;

use ast_grep_language::SupportLang;

use crate::ledger::gix_source::Listing;
use crate::native_code;

use crate::syntax::{Node, Root};

pub(super) fn is_test_file(listing: &Listing, path: &Path, language: SupportLang) -> bool {
    if language == SupportLang::Go {
        return native_code::is_go_test(path);
    }
    listing.absolute(path).is_some_and(|absolute| {
        absolute.ancestors().any(|directory| {
            directory.file_name().is_some_and(|name| name == "tests")
                && directory
                    .parent()
                    .is_some_and(|root| listing.exists(&root.join("Cargo.toml")))
        })
    })
}

pub(super) fn public_definitions(
    root: &Root,
    language: SupportLang,
    mut record: impl FnMut(&str, usize),
) {
    let mut emit = |name: Node<'_>| record(&name.text(), name.start_pos().line() + 1);
    for item in root.root().named_children() {
        match language {
            SupportLang::Go => {
                if item.kind() == "function_declaration" {
                    if let Some(name) = item.field("name").filter(go_exported) {
                        emit(name);
                    }
                } else if matches!(
                    item.kind().as_ref(),
                    "type_declaration" | "const_declaration" | "var_declaration"
                ) {
                    for spec in item.dfs().filter(|node| {
                        matches!(
                            node.kind().as_ref(),
                            "type_spec" | "type_alias" | "const_spec" | "var_spec"
                        )
                    }) {
                        for name in spec.field_children("name").filter(go_exported) {
                            emit(name);
                        }
                    }
                }
            }
            SupportLang::Rust => rust_exports(&item, &mut emit),
            _ => {}
        }
    }
}

fn go_exported(name: &Node<'_>) -> bool {
    name.is_named() && name.text().chars().next().is_some_and(char::is_uppercase)
}

fn rust_exports<'t>(item: &Node<'t>, emit: &mut impl FnMut(Node<'t>)) {
    if native_code::rust_has_attribute(item, "test") {
        return;
    }
    if !item
        .named_children()
        .any(|child| child.kind() == "visibility_modifier" && child.text() == "pub")
    {
        return;
    }
    if matches!(
        item.kind().as_ref(),
        "function_item"
            | "struct_item"
            | "enum_item"
            | "union_item"
            | "trait_item"
            | "type_item"
            | "const_item"
            | "static_item"
    ) && let Some(name) = item.field("name")
    {
        emit(name);
    }
    if item.kind() == "mod_item"
        && let Some(body) = item.field("body")
    {
        for child in body.named_children() {
            rust_exports(&child, emit);
        }
    }
}
