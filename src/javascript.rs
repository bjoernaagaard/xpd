//! Syntax shared by JavaScript and TypeScript workflow surveys.

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;

use ast_grep_language::SupportLang;

use crate::syntax::Node;

/// Matches the parsers used for JavaScript, TypeScript, JSX, and TSX.
pub(crate) fn is_js_ts(language: SupportLang) -> bool {
    matches!(
        language,
        SupportLang::JavaScript | SupportLang::TypeScript | SupportLang::Tsx
    )
}

/// Returns uninterpolated string content as written in the source.
pub(crate) fn string_literal(node: &Node<'_>) -> Option<String> {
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
pub(crate) fn call_arguments<'t>(call: &Node<'t>) -> impl Iterator<Item = Node<'t>> {
    call.field("arguments")
        .into_iter()
        .flat_map(|args| args.named_children().collect::<Vec<_>>())
        .filter(|node| node.kind() != "comment")
}

/// Returns a literal module specifier from an ES import, re-export, or require/import call.
pub(crate) fn module_source(node: &Node<'_>) -> Option<String> {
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
    string_literal(&source)
}

/// Resolves the written local bindings of ES and `CommonJS` imports.
pub(crate) fn import_bindings<'t>(
    module: &Node<'t>,
    mut binding: impl FnMut(&str, &Node<'t>, &str, Option<&Node<'t>>),
) {
    for node in module.dfs() {
        match node.kind().as_ref() {
            "import_clause" | "import_require_clause" => {
                let source = if node.kind() == "import_require_clause" {
                    module_source(&node)
                } else {
                    node.parent().as_ref().and_then(module_source)
                };
                let Some(source) = source else { continue };
                if node
                    .parent()
                    .is_some_and(|parent| parent.children().any(|child| child.kind() == "type"))
                {
                    continue;
                }
                for child in node.named_children() {
                    match child.kind().as_ref() {
                        "identifier" => {
                            let export = if node.kind() == "import_require_clause" {
                                "*"
                            } else {
                                "default"
                            };
                            binding(&source, &child, export, None);
                        }
                        "namespace_import" => {
                            if let Some(name) = child.named_children().last() {
                                binding(&source, &name, "*", None);
                            }
                        }
                        "named_imports" => {
                            for specifier in child.named_children() {
                                if let Some(name) = specifier.field("name")
                                    && !specifier.children().any(|child| child.kind() == "type")
                                {
                                    let local =
                                        specifier.field("alias").unwrap_or_else(|| name.clone());
                                    binding(&source, &local, &name.text(), None);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            "variable_declarator" => {
                let (Some(name), Some(value)) = (node.field("name"), node.field("value")) else {
                    continue;
                };
                let Some(value) = unwrap_module_expression(value) else {
                    continue;
                };
                let (module, member) = if value.kind() == "member_expression" {
                    let (Some(object), Some(property)) =
                        (value.field("object"), value.field("property"))
                    else {
                        continue;
                    };
                    (object, Some(property))
                } else {
                    (value, None)
                };
                let Some(call) = module_call(&module) else {
                    continue;
                };
                let Some(source) = module_source(&call) else {
                    continue;
                };
                match name.kind().as_ref() {
                    "identifier" => binding(
                        &source,
                        &name,
                        &member.as_ref().map_or_else(|| "*".into(), Node::text),
                        Some(&call),
                    ),
                    "object_pattern" => {
                        for field in name.named_children() {
                            if field.kind() == "shorthand_property_identifier_pattern" {
                                binding(&source, &field, &field.text(), Some(&call));
                            } else if let (Some(key), Some(local)) =
                                (field.field("key"), field.field("value"))
                                && local.kind() == "identifier"
                            {
                                let key =
                                    string_literal(&key).unwrap_or_else(|| key.text().into_owned());
                                binding(&source, &local, &key, Some(&call));
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

/// Resolves a direct require or awaited import using the lexical bindings in the file.
pub(crate) fn module_call_source<'t>(node: &Node<'t>, bindings: &JsBindings<'t>) -> Option<String> {
    let call = module_call(node)?;
    if bindings.is_local_require(&call) {
        return None;
    }
    module_source(&call)
}

fn module_call<'t>(node: &Node<'t>) -> Option<Node<'t>> {
    let call = unwrap_module_expression(node.clone())?;
    (call.kind() == "call_expression").then_some(call)
}

fn unwrap_module_expression(mut node: Node<'_>) -> Option<Node<'_>> {
    while matches!(
        node.kind().as_ref(),
        "await_expression" | "parenthesized_expression"
    ) {
        let inner = node
            .named_children()
            .find(|child| child.kind() != "comment")?;
        node = inner;
    }
    Some(node)
}

/// Matches nodes that introduce a function body in either JS/TS parser.
pub(crate) fn is_function(node: &Node<'_>) -> bool {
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

/// The lexical declarations visible to JS/TS workflow analysis.
#[derive(Default)]
pub(crate) struct JsBindings<'t> {
    names: HashMap<String, Vec<JsBinding<'t>>>,
}

/// A named declaration and the source range in which it shadows outer names.
pub(crate) struct JsBinding<'t> {
    pub(crate) name: Node<'t>,
    pub(crate) declaration: Node<'t>,
    scope: Range<usize>,
}

impl<'t> JsBinding<'t> {
    /// Returns the declaration node only when it binds this name directly.
    pub(crate) fn direct_declaration(&self) -> Option<&Node<'t>> {
        let declared = self
            .declaration
            .field("name")
            .or_else(|| self.declaration.field("pattern"))?;
        (declared.range() == self.name.range()).then_some(&self.declaration)
    }

    /// Returns the initializer of a directly declared const binding.
    pub(crate) fn const_initializer(&self) -> Option<Node<'t>> {
        let declaration = self.direct_declaration()?;
        let statement = declaration.parent()?;
        (statement.kind() == "lexical_declaration"
            && statement.children().any(|child| child.kind() == "const"))
        .then(|| declaration.field("value"))
        .flatten()
    }
}

impl<'t> JsBindings<'t> {
    /// Collects runtime module imports, declarations, destructuring, and parameters.
    pub(crate) fn read(module: &Node<'t>) -> Self {
        let mut bindings = Self::default();
        for node in module.dfs() {
            let (name, scope) = match node.kind().as_ref() {
                "variable_declarator" => {
                    let scope = if node
                        .parent()
                        .is_some_and(|parent| parent.kind() == "variable_declaration")
                    {
                        DeclarationScope::Function
                    } else {
                        DeclarationScope::Block
                    };
                    (node.field("name"), declaration_scope(&node, module, scope))
                }
                "function_declaration"
                | "generator_function_declaration"
                | "class_declaration"
                | "abstract_class_declaration"
                | "enum_declaration" => (
                    node.field("name"),
                    declaration_scope(&node, module, DeclarationScope::Block),
                ),
                "function_expression" | "generator_function" | "class" => {
                    (node.field("name"), node.range())
                }
                "arrow_function" | "catch_clause" => (node.field("parameter"), node.range()),
                "required_parameter" | "optional_parameter" => (
                    node.field("pattern").or_else(|| node.field("name")),
                    declaration_scope(&node, module, DeclarationScope::Function),
                ),
                _ if node
                    .parent()
                    .is_some_and(|parent| parent.kind() == "formal_parameters")
                    && !matches!(
                        node.kind().as_ref(),
                        "required_parameter" | "optional_parameter"
                    ) =>
                {
                    (
                        Some(node.clone()),
                        declaration_scope(&node, module, DeclarationScope::Function),
                    )
                }
                _ => continue,
            };
            if let Some(name) = name {
                binding_names(&name, &mut |name| {
                    bindings.insert(name, &node, scope.clone());
                });
            }
        }
        import_bindings(module, |_, name, _, call| {
            if call.is_none()
                && let Some(import) = name
                    .ancestors()
                    .find(|parent| parent.kind() == "import_statement")
            {
                bindings.insert(name, &import, module.range());
            }
        });
        for entries in bindings.names.values_mut() {
            entries
                .sort_unstable_by_key(|binding| (binding.scope.start, binding.name.range().start));
        }
        bindings
    }

    fn insert(&mut self, name: &Node<'t>, declaration: &Node<'t>, scope: Range<usize>) {
        self.names
            .entry(name.text().into_owned())
            .or_default()
            .push(JsBinding {
                name: name.clone(),
                declaration: declaration.clone(),
                scope,
            });
    }

    /// Finds the innermost binding for an identifier used at this point in the source.
    pub(crate) fn lookup(&self, name: &Node<'t>) -> Option<&JsBinding<'t>> {
        let entries = self.names.get(name.text().as_ref())?;
        let pos = name.range().start;
        let upper = entries.partition_point(|binding| binding.scope.start <= pos);
        entries[..upper]
            .iter()
            .filter(|binding| pos < binding.scope.end)
            .min_by_key(|binding| (binding.scope.len(), binding.name.range().start))
    }

    /// Iterates declared names, including those with an initializer used as a chart component.
    pub(crate) fn declarations(&self) -> impl Iterator<Item = &JsBinding<'t>> {
        self.names.values().flatten()
    }

    /// Checks whether a call uses a local binding for `CommonJS` require.
    pub(crate) fn is_local_require(&self, call: &Node<'t>) -> bool {
        call.field("function").is_some_and(|function| {
            function.text() == "require" && self.lookup(&function).is_some()
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DeclarationScope {
    Block,
    Function,
}

fn declaration_scope(node: &Node<'_>, module: &Node<'_>, scope: DeclarationScope) -> Range<usize> {
    node.ancestors()
        .find(|parent| {
            is_function(parent)
                || scope == DeclarationScope::Block
                    && matches!(
                        parent.kind().as_ref(),
                        "statement_block" | "for_statement" | "for_in_statement" | "switch_body"
                    )
        })
        .map_or_else(|| module.range(), |parent| parent.range())
}

/// Visits identifier names bound by a declaration or destructuring pattern.
pub(crate) fn binding_names<'t>(node: &Node<'t>, record: &mut impl FnMut(&Node<'t>)) {
    match node.kind().as_ref() {
        "identifier" | "type_identifier" | "shorthand_property_identifier_pattern" => record(node),
        "array_pattern" | "object_pattern" | "rest_pattern" => {
            for child in node.named_children() {
                binding_names(&child, record);
            }
        }
        "pair_pattern" | "assignment_pattern" | "object_assignment_pattern" => {
            if let Some(binding) = node.field("value").or_else(|| node.field("left")) {
                binding_names(&binding, record);
            }
        }
        _ => {}
    }
}

/// Matches common JS/TS test file names and test directories.
pub(crate) fn is_test_file(path: &Path) -> bool {
    path.file_stem()
        .and_then(|stem| Path::new(stem).extension())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("test") || ext.eq_ignore_ascii_case("spec"))
        || path.components().any(|part| {
            matches!(
                part.as_os_str().to_str(),
                Some("__tests__" | "test" | "tests")
            )
        })
}
