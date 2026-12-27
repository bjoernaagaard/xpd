//! JavaScript and TypeScript share a module graph and resolve imports across grammars.

mod resolution;
mod symbols;

use std::ops::Range;
use std::path::Path;

use ast_grep_language::{LanguageExt, SupportLang};
use xpd_graph::{
    ExtractContext, GraphLanguage, ImportEdge, ImportScope, LanguageBackend, ModuleGraphFacts,
};

use crate::{Node, facts};
use resolution::{EXTENSIONS, TsConfig, package_entry};

pub struct JavaScriptBackend;

impl LanguageBackend for JavaScriptBackend {
    fn language(&self) -> GraphLanguage {
        GraphLanguage::JavaScript
    }

    fn supports_path(&self, path: &Path) -> bool {
        path.extension()
            .and_then(|part| part.to_str())
            .is_some_and(|ext| EXTENSIONS.contains(&ext))
    }

    fn extract_facts(&self, ctx: &ExtractContext<'_>) -> Option<ModuleGraphFacts> {
        let (language, grammar) = match ctx.absolute.extension()?.to_str()? {
            "js" | "jsx" | "mjs" | "cjs" => (GraphLanguage::JavaScript, SupportLang::JavaScript),
            "ts" | "mts" | "cts" => (GraphLanguage::TypeScript, SupportLang::TypeScript),
            "tsx" => (GraphLanguage::TypeScript, SupportLang::Tsx),
            _ => return None,
        };
        let parsed = grammar.ast_grep(ctx.text);
        let root = parsed.root();
        let mut result = facts(ctx, language, &root);
        let path = Path::new(ctx.tracked.unwrap_or(ctx.shown));
        result.module_name = Some(path.with_extension("").to_string_lossy().replace('\\', "/"));
        result.zone = symbols::zone(path, result.zone, ctx.text);
        result.entry_points.is_entrypoint = ctx.text.starts_with("#!")
            || symbols::is_conventional_entrypoint(path)
            || package_entry(ctx);
        symbols::collect(&root, &mut result);
        let config = TsConfig::find(ctx);
        let shadowed = require_scopes(&root);
        for node in root.dfs() {
            if node.kind() == "call_expression"
                && node
                    .field("function")
                    .is_some_and(|f| f.text() == "require")
                && shadowed
                    .iter()
                    .any(|scope| scope.contains(&node.range().start))
            {
                continue;
            }
            let Some(source) = module_source(&node) else {
                continue;
            };
            let Some(target) = config.resolve(ctx, &source) else {
                continue;
            };
            if target == ctx.absolute {
                continue;
            }
            let scope = import_scope(&node);
            let line = node.start_pos().line() + 1;
            let before = result.imports.len();
            if node.kind() != "call_expression" {
                for part in node.dfs() {
                    let (name, bound) = match part.kind().as_ref() {
                        "import_specifier" | "export_specifier" => {
                            let Some(name) = part.field("name") else {
                                continue;
                            };
                            let bound = part.field("alias").unwrap_or_else(|| name.clone());
                            (Some(name.text().into_owned()), bound)
                        }
                        "namespace_import" | "namespace_export" => {
                            let Some(bound) = part.named_children().last() else {
                                continue;
                            };
                            (None, bound)
                        }
                        "identifier"
                            if part.parent().is_some_and(|n| n.kind() == "import_clause") =>
                        {
                            (Some("default".to_owned()), part.clone())
                        }
                        _ => continue,
                    };
                    let scope = if part.children().any(|n| n.kind() == "type") {
                        ImportScope::TypeChecking
                    } else {
                        scope
                    };
                    let bound = bound.text().into_owned();
                    *result
                        .references
                        .import_mentions
                        .entry(bound.clone())
                        .or_default() += 1;
                    result.imports.push(ImportEdge {
                        target: target.clone(),
                        name,
                        bound,
                        line,
                        scope,
                    });
                }
            }
            if before == result.imports.len() {
                result.imports.push(ImportEdge {
                    target,
                    name: None,
                    bound: source,
                    line,
                    scope,
                });
            }
        }
        Some(result)
    }
}

fn import_scope(node: &Node<'_>) -> ImportScope {
    if node.kind() != "call_expression" {
        let declaration = if node.kind() == "import_require_clause" {
            node.parent()
        } else {
            None
        };
        return if declaration
            .as_ref()
            .unwrap_or(node)
            .children()
            .any(|n| n.kind() == "type")
        {
            ImportScope::TypeChecking
        } else {
            ImportScope::TopLevel
        };
    }
    let awaited = node
        .ancestors()
        .find(|parent| parent.kind() != "parenthesized_expression")
        .is_some_and(|parent| parent.kind() == "await_expression");
    if node.field("function").is_some_and(|f| f.text() == "import") && !awaited
        || node.ancestors().any(|ancestor| {
            is_function(&ancestor)
                || matches!(
                    ancestor.kind().as_ref(),
                    "if_statement"
                        | "switch_case"
                        | "switch_default"
                        | "ternary_expression"
                        | "catch_clause"
                        | "for_statement"
                        | "for_in_statement"
                        | "while_statement"
                        | "do_statement"
                )
                || ancestor.kind() == "binary_expression"
                    && ancestor
                        .field("operator")
                        .is_some_and(|op| matches!(op.text().as_ref(), "&&" | "||" | "??"))
                    && ancestor
                        .field("right")
                        .is_some_and(|right| right.range().contains(&node.range().start))
        })
    {
        ImportScope::Deferred
    } else {
        ImportScope::TopLevel
    }
}

/// A locally bound require is an ordinary function call.
fn require_scopes(root: &Node<'_>) -> Vec<Range<usize>> {
    let mut scopes = Vec::new();
    for node in root.dfs().filter(|n| {
        matches!(
            n.kind().as_ref(),
            "identifier" | "shorthand_property_identifier_pattern"
        ) && n.text() == "require"
    }) {
        let mut current = node;
        while let Some(parent) = current.parent() {
            let field = |key| {
                parent
                    .field(key)
                    .is_some_and(|n| n.node_id() == current.node_id())
            };
            let function_only = match parent.kind().as_ref() {
                "array_pattern" | "object_pattern" | "rest_pattern" => {
                    current = parent;
                    continue;
                }
                "pair_pattern" if field("value") => {
                    current = parent;
                    continue;
                }
                "assignment_pattern" if field("left") => {
                    current = parent;
                    continue;
                }
                "import_clause" | "namespace_import" | "import_require_clause" => {
                    scopes.push(root.range());
                    break;
                }
                "import_specifier" if field("alias") || parent.field("alias").is_none() => {
                    scopes.push(root.range());
                    break;
                }
                "variable_declarator" if field("name") => parent
                    .parent()
                    .is_some_and(|p| p.kind() == "variable_declaration"),
                "function_declaration" | "class_declaration" if field("name") => false,
                "function_expression" if field("name") => {
                    scopes.push(parent.range());
                    break;
                }
                "arrow_function" | "catch_clause" if field("parameter") => {
                    scopes.push(parent.range());
                    break;
                }
                "required_parameter" | "optional_parameter"
                    if field("pattern") || field("name") =>
                {
                    true
                }
                "formal_parameters" => true,
                _ => break,
            };
            let scope = parent.ancestors().find(|ancestor| {
                is_function(ancestor)
                    || !function_only
                        && matches!(
                            ancestor.kind().as_ref(),
                            "statement_block"
                                | "for_statement"
                                | "for_in_statement"
                                | "switch_body"
                        )
            });
            scopes.push(scope.as_ref().unwrap_or(root).range());
            break;
        }
    }
    scopes
}

/// Returns uninterpolated string content as written in the source.
fn js_string_literal(node: &Node<'_>) -> Option<String> {
    let raw = node.text();
    let quote = match node.kind().as_ref() {
        "string" => raw.chars().next()?,
        "template_string" if !raw.contains("${") => '`',
        _ => return None,
    };
    raw.strip_prefix(quote)?
        .strip_suffix(quote)
        .map(str::to_owned)
}

/// Returns positional call arguments, excluding comments.
fn call_arguments<'t>(call: &Node<'t>) -> impl Iterator<Item = Node<'t>> {
    call.field("arguments")
        .into_iter()
        .flat_map(|args| args.named_children().collect::<Vec<_>>())
        .filter(|node| node.kind() != "comment")
}

/// Returns a literal module specifier from an ES import, re-export, or require/import call.
fn module_source(node: &Node<'_>) -> Option<String> {
    let source = match node.kind().as_ref() {
        "import_statement" | "export_statement" | "import_require_clause" => {
            node.field("source")?
        }
        "call_expression" => {
            let function = node.field("function")?;
            if !matches!(function.text().as_ref(), "require" | "import") {
                return None;
            }
            call_arguments(node).next()?
        }
        _ => return None,
    };
    js_string_literal(&source)
}

/// Matches nodes that introduce a function body in either JS/TS parser.
fn is_function(node: &Node<'_>) -> bool {
    matches!(
        node.kind().as_ref(),
        "function_declaration"
            | "function_expression"
            | "arrow_function"
            | "method_definition"
            | "generator_function"
            | "generator_function_declaration"
    )
}
