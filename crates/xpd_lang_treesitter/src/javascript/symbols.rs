//! File intent, exported names and declaration references.

use std::collections::BTreeSet;
use std::path::Path;

use xpd_graph::{ModuleGraphFacts, Zone};

use super::{Node, js_string_literal};
use crate::{definition, identifiers};

pub(super) fn zone(path: &Path, initial: Zone, text: &str) -> Zone {
    let lower = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let has_dir = |names: &[&str]| {
        path.iter()
            .filter_map(|part| part.to_str())
            .any(|part| names.contains(&part))
    };
    if initial == Zone::Vendor || has_dir(&["node_modules"]) {
        return Zone::Vendor;
    }
    if initial == Zone::Generated
        || xpd_graph::is_minified_js(path, text)
        || has_dir(&["dist", "build", ".next", ".nuxt", ".svelte-kit", "out"])
        || [".gen.ts", ".gen.js", ".pb.ts", ".pb.js", "_pb.ts", "_pb.js"]
            .iter()
            .any(|suffix| lower.ends_with(suffix))
    {
        return Zone::Generated;
    }
    if [".d.ts", ".d.mts", ".d.cts"]
        .iter()
        .any(|suffix| lower.ends_with(suffix))
    {
        return Zone::Config;
    }
    if [".test.", ".spec.", ".stories.", ".story.", ".bench."]
        .iter()
        .any(|part| lower.contains(part))
        || has_dir(&[
            "__tests__",
            "test",
            "tests",
            "fixtures",
            "mocks",
            "__mocks__",
            "stories",
            "e2e",
            "cypress",
            "playwright",
            "benchmarks",
            "testdata",
            "snapshots",
        ])
    {
        return Zone::Test;
    }
    if lower.contains(".config.")
        || lower.contains(".run.")
        || [
            ".eslintrc",
            ".prettierrc",
            "gulpfile.",
            "gruntfile.",
            "knexfile.",
        ]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
    {
        return Zone::Config;
    }
    if has_dir(&["scripts", "bin", "tools", "examples", "docs"]) {
        return Zone::Script;
    }
    Zone::Production
}

/// Whether `path` is a barrel `index.*` file.
fn is_index_module(path: &Path) -> bool {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .is_some_and(|stem| stem == "index")
}

/// Whether `path` follows a conventional application, CLI, worker, or framework route entrypoint.
pub(super) fn is_conventional_entrypoint(path: &Path) -> bool {
    if is_index_module(path) {
        return true;
    }
    let stem = path
        .file_stem()
        .and_then(|part| part.to_str())
        .unwrap_or("");
    let lower = stem.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "main"
            | "app"
            | "server"
            | "cli"
            | "worker"
            | "sw"
            | "service-worker"
            | "instrumentation"
            | "middleware"
            | "register"
            | "preload"
            | "env"
            | "global"
            | "vite-env"
            | "page"
            | "layout"
            | "route"
            | "loading"
            | "error"
            | "not-found"
            | "template"
            | "default"
            | "global-error"
            | "opengraph-image"
            | "sitemap"
            | "robots"
            | "icon"
            | "hooks.server"
            | "hooks.client"
    ) || lower.starts_with("entry")
        || lower.starts_with("polyfill")
        || lower.starts_with("+page")
        || lower.starts_with("+layout")
        || lower.starts_with("+server")
        || lower.starts_with("+error")
        || lower.starts_with('_')
    {
        return true;
    }
    path.components()
        .filter_map(|part| part.as_os_str().to_str())
        .any(|dir| {
            matches!(
                dir,
                "pages" | "routes" | "api" | "functions" | "netlify" | "supabase"
            )
        })
}

fn is_commonjs_export_statement(stmt: &Node<'_>) -> bool {
    let Some(expr) = stmt.named_children().next() else {
        return false;
    };
    if expr.kind() != "assignment_expression" {
        return false;
    }
    let Some(left) = expr.field("left") else {
        return false;
    };
    let text = left.text();
    text == "module.exports"
        || text.starts_with("module.exports.")
        || text.starts_with("module.exports[")
        || text.starts_with("exports.")
        || text.starts_with("exports[")
}

pub(super) fn collect(root: &Node<'_>, result: &mut ModuleGraphFacts) {
    let mut exports = BTreeSet::new();
    let mut exported_locals = BTreeSet::new();
    let mut facade = true;
    let mut has_export = false;
    let mut dynamic = false;
    let mut pending_decorator = false;
    for item in root.named_children() {
        match item.kind().as_ref() {
            "comment" | "hash_bang_line" | "empty_statement" | "import_statement" => continue,
            "decorator" => {
                pending_decorator = true;
                continue;
            }
            "expression_statement"
                if item
                    .named_children()
                    .next()
                    .is_some_and(|expr| expr.kind() == "string") =>
            {
                continue;
            }
            _ => {}
        }
        let decorated = std::mem::take(&mut pending_decorator)
            || item.named_children().any(|n| n.kind() == "decorator");
        let exported = item.kind() == "export_statement";
        let default = exported && item.children().any(|n| n.kind() == "default");
        if exported {
            has_export = true;
            if default {
                exports.insert("default".to_owned());
            }
            if let Some(clause) = item.named_children().find(|n| n.kind() == "export_clause") {
                for spec in clause.named_children() {
                    if let Some(local) = spec.field("name") {
                        let alias = spec.field("alias").unwrap_or_else(|| local.clone());
                        exports.insert(alias.text().into_owned());
                        if item.field("source").is_none() {
                            exported_locals.insert(local.text().into_owned());
                        }
                    }
                }
                continue;
            }
            if item.field("source").is_some() {
                if let Some(namespace) = item
                    .named_children()
                    .find(|n| n.kind() == "namespace_export")
                    .and_then(|n| n.named_children().last())
                {
                    exports.insert(namespace.text().into_owned());
                } else {
                    dynamic = true;
                }
                continue;
            }
            if let Some(value) = item.field("value")
                && value.kind() == "identifier"
            {
                exported_locals.insert(value.text().into_owned());
                continue;
            }
        }
        facade = false;
        if is_commonjs_export_statement(&item) {
            has_export = true;
            dynamic = true;
        }
        let decl = item.field("declaration").unwrap_or(item);
        let decorated = decorated || decl.named_children().any(|n| n.kind() == "decorator");
        let declarations = if matches!(
            decl.kind().as_ref(),
            "lexical_declaration" | "variable_declaration"
        ) {
            decl.named_children()
                .filter(|n| n.kind() == "variable_declarator")
                .collect()
        } else {
            vec![decl]
        };
        for node in declarations {
            let name = node.field("name");
            if exported
                && !default
                && let Some(name) = &name
            {
                exports.insert(name.text().into_owned());
            }
            let named = matches!(
                node.kind().as_ref(),
                "function_declaration"
                    | "generator_function_declaration"
                    | "class_declaration"
                    | "abstract_class_declaration"
                    | "interface_declaration"
                    | "type_alias_declaration"
                    | "enum_declaration"
            ) || node.kind() == "variable_declarator"
                && node.field("value").is_some_and(|v| {
                    matches!(
                        v.kind().as_ref(),
                        "arrow_function" | "function_expression" | "generator_function" | "class"
                    )
                });
            if named
                && let Some(name) = name
                && matches!(name.kind().as_ref(), "identifier" | "type_identifier")
            {
                result
                    .definitions
                    .push(definition(&node, &name, decorated, exported));
            } else {
                result
                    .references
                    .top_level_mentions
                    .extend(identifiers(&node, None));
            }
        }
    }
    for def in &mut result.definitions {
        def.is_exported |= exported_locals.contains(&def.name);
    }
    result.exports.is_facade = has_export && facade;
    result.exports.static_exports = (!dynamic).then(|| exports.into_iter().collect());
    result.suppress_orphan = !has_export;
    for node in root.dfs() {
        match node.kind().as_ref() {
            "identifier"
            | "type_identifier"
            | "property_identifier"
            | "shorthand_property_identifier"
            | "shorthand_property_identifier_pattern" => {
                *result
                    .references
                    .mentions
                    .entry(node.text().into_owned())
                    .or_default() += 1;
            }
            "string" | "template_string" => {
                if let Some(value) = js_string_literal(&node)
                    && !value.is_empty()
                    && value.len() <= 160
                {
                    result.references.quoted.insert(value);
                }
            }
            _ => {}
        }
    }
}
