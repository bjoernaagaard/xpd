//! Per-file Python fact extraction and cross-module untangle coordination.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::imports::{self, Import};
use crate::syntax::{Node, Root};

use super::Finding;
use super::module_graph::ModuleImportGraph;
use super::symbol_reach::ProjectSymbolIndex;
use crate::zones::{EntryPoints, Zone, classify_file_zone};

/// One surveyed Python file of the project with its extracted syntax facts.
#[derive(Debug)]
pub(super) struct SurveyedModule {
    /// The path as the ledger prints it.
    pub(super) shown: String,
    /// The absolute path, which an import resolves to.
    pub(super) file: PathBuf,
    /// The path below the top of the repository, which the history names.
    pub(super) tracked: Option<String>,
    pub(super) facts: ModuleFacts,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Bindings {
    Static,
    #[default]
    Dynamic,
}

/// Syntax and structural facts extracted from one Python file in isolation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ModuleFacts {
    pub(super) zone: Zone,
    pub(super) module_name: Option<String>,
    pub(super) loc: usize,
    #[serde(default)]
    pub(super) statements: usize,
    #[serde(default)]
    pub(super) doc: Option<String>,
    pub(super) has_dunder_all: bool,
    /// The names of a static `__all__` list or tuple of string literals, `None` when it is absent
    /// or built dynamically.
    #[serde(default)]
    pub(super) static_all: Option<Vec<String>>,
    /// The module evaluates code, star-imports or reflects on attributes, so its bindings cannot
    /// be resolved statically.
    #[serde(default)]
    pub(super) bindings: Bindings,
    pub(super) has_main_guard: bool,
    pub(super) is_facade: bool,
    pub(super) imports: Vec<Import>,
    /// How often each identifier is written in the file.
    pub(super) mentions: HashMap<String, usize>,
    /// How often each identifier is written in an import statement.
    pub(super) import_mentions: HashMap<String, usize>,
    /// Identifiers referenced by module top-level code outside top-level definitions.
    pub(super) top_level_mentions: HashSet<String>,
    /// The strings that hold one identifier, as `__all__` and `getattr` name a definition.
    pub(super) quoted: HashSet<String>,
    /// Dotted module paths written as strings, such as `"pkg.plugins.foo"`.
    pub(super) quoted_modules: HashSet<String>,
    pub(super) definitions: Vec<TopLevelDefinition>,
    /// The name of every `def`, also of a method and of a nested function.
    pub(super) function_names: Vec<String>,
    pub(super) calls: Vec<ParsedCall>,
}

/// A function or class at the top of a Python module.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct TopLevelDefinition {
    pub(super) name: String,
    pub(super) line: usize,
    pub(super) decorated: bool,
    /// `None` for a class, and for a function with `*args` or `**kwargs`, whose calls cannot be
    /// matched to its parameters.
    pub(super) parameters: Option<Vec<FunctionParameter>>,
    /// Identifiers referenced inside this definition or its decorators.
    pub(super) references: HashSet<String>,
    /// Target callee name when this top-level function is a single-statement call wrapper.
    #[serde(default)]
    pub(super) thin_wrapper_callee: Option<String>,
}

/// One formal parameter of a top-level Python function.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct FunctionParameter {
    pub(super) name: String,
    pub(super) default: bool,
    /// The parameter can be passed by position.
    pub(super) positional: bool,
}

/// One call site, indexed by the last part of the name it calls.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ParsedCall {
    pub(super) name: String,
    pub(super) line: usize,
    /// The text of each argument that is a literal, and `None` for any other argument.
    pub(super) positional: Vec<Option<String>>,
    pub(super) keywords: Vec<(String, Option<String>)>,
    /// The call unpacks `*args` or `**kwargs`, so its arguments cannot be matched.
    pub(super) splat: bool,
}

/// Whether `path` is a package `__init__.py` module.
pub(super) fn is_init_py(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == "__init__.py")
}

/// One-based starting line number of a syntax node.
pub(super) fn node_line(node: &Node<'_>) -> usize {
    node.start_pos().line() + 1
}

/// Counts executable Python statements in a parsed module, skipping comments and docstrings.
fn count_module_statements(root: &Node<'_>) -> usize {
    let mut total = 0;
    for node in root.dfs() {
        let kind = node.kind();
        if matches!(
            kind.as_ref(),
            "expression_statement"
                | "return_statement"
                | "delete_statement"
                | "raise_statement"
                | "pass_statement"
                | "break_statement"
                | "continue_statement"
                | "global_statement"
                | "nonlocal_statement"
                | "assert_statement"
                | "import_statement"
                | "import_from_statement"
                | "future_import_statement"
                | "type_alias_statement"
                | "exec_statement"
                | "print_statement"
                | "if_statement"
                | "for_statement"
                | "while_statement"
                | "with_statement"
                | "try_statement"
                | "match_statement"
                | "function_definition"
                | "class_definition"
        ) && !crate::python_ast::is_docstring(&node)
        {
            total += 1;
        }
    }
    total
}

/// Extracts the first non-empty summary line of a module's leading docstring, if present.
fn module_doc_summary(root: &Node<'_>) -> Option<String> {
    let first = root
        .named_children()
        .find(|child| !child.kind().contains("comment"))?;
    if first.kind() != "expression_statement" {
        return None;
    }
    let string_node = first.named_children().next()?;
    let raw = crate::syntax::python_string_literal(&string_node)?;
    let line = raw.lines().map(str::trim).find(|line| !line.is_empty())?;
    let mut summary: String = line.chars().take(88).collect();
    if line.chars().count() > 88 {
        summary.push_str("...");
    }
    Some(summary)
}

/// Extracts syntax, import, call, branch, and local finding facts for one Python module.
pub(super) fn extract_module_facts(
    path: &Path,
    zone_path: &Path,
    root: &Root,
    text: &str,
    exists: impl Fn(&Path) -> bool,
) -> ModuleFacts {
    let zone = classify_file_zone(zone_path);
    let module_root = root.root();
    let top_summary = inspect_top_level(&module_root);
    let mut facts = ModuleFacts {
        zone,
        module_name: imports::module_name(path, &exists),
        loc: text.lines().count(),
        statements: count_module_statements(&module_root),
        doc: module_doc_summary(&module_root),
        has_dunder_all: top_summary.has_dunder_all,
        static_all: crate::codemod::python_workspace::literal_exports(root).map(|items| {
            items
                .iter()
                .filter_map(crate::syntax::python_string_literal)
                .collect()
        }),
        bindings: if crate::codemod::python_workspace::reflective(root) {
            Bindings::Dynamic
        } else {
            Bindings::Static
        },
        has_main_guard: top_summary.has_main_guard,
        is_facade: top_summary.is_facade,
        imports: imports::imported_with(path, root, &exists),
        mentions: HashMap::new(),
        import_mentions: HashMap::new(),
        top_level_mentions: top_summary.mentions,
        quoted: HashSet::new(),
        quoted_modules: HashSet::new(),
        definitions: definitions(root),
        function_names: Vec::new(),
        calls: Vec::new(),
    };
    for node in module_root.dfs() {
        match node.kind().as_ref() {
            "identifier" => {
                let name = node.text().into_owned();
                let imported = node.ancestors().any(|above| {
                    matches!(
                        above.kind().as_ref(),
                        "import_statement" | "import_from_statement"
                    )
                });
                if imported {
                    *facts.import_mentions.entry(name.clone()).or_default() += 1;
                }
                *facts.mentions.entry(name).or_default() += 1;
            }
            "string_content" => {
                let content = node.text();
                let trimmed = content.trim_start_matches('.');
                if is_identifier_like(trimmed) {
                    facts.quoted.insert(trimmed.to_owned());
                } else if let Some((module, attr)) = trimmed.split_once(':')
                    && (is_dotted_module_string(module) || is_identifier_like(module))
                    && (is_dotted_module_string(attr) || is_identifier_like(attr))
                {
                    facts.quoted_modules.insert(module.to_owned());
                    if let Some(stem) = module.rsplit('.').next() {
                        facts.quoted.insert(stem.to_owned());
                    }
                    if let Some(root_attr) = attr.split('.').next() {
                        facts.quoted.insert(root_attr.to_owned());
                    }
                } else if is_dotted_module_string(trimmed) {
                    facts.quoted_modules.insert(trimmed.to_owned());
                    if let Some(leaf) = trimmed.rsplit('.').next() {
                        facts.quoted.insert(leaf.to_owned());
                    }
                }
                facts.quoted.extend(names_used_as_code(&content));
            }
            "function_definition" => {
                if let Some(name) = node.field("name") {
                    facts.function_names.push(name.text().into_owned());
                }
            }
            "call" => facts.calls.extend(parse_call(&node)),
            _ => {}
        }
    }
    facts
}

/// Computes all cross-module untangle findings across the surveyed Python modules.
pub(super) fn cross_module_findings(
    modules: &[SurveyedModule],
    entry_points: &EntryPoints,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    let graph = ModuleImportGraph::new(modules);
    let project = ProjectSymbolIndex::new(modules);
    findings.extend(graph.cycles());
    findings.extend(graph.orphaned(entry_points, &project));
    findings.extend(graph.single_use(entry_points));
    findings.extend(project.unreferenced(entry_points));
    findings.extend(project.single_use_wrappers(entry_points));
    findings.extend(super::reexport::private_import_reexport_findings(
        modules, &graph,
    ));
    findings
}

/// The names that the text of a string uses the way code does: called, as in a doctest that
/// writes `total(rows)`, or read from an object, as in source built from `module.Name`. Prose
/// that only mentions a name does not count.
fn names_used_as_code(text: &str) -> Vec<String> {
    let identifier = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    let bytes = text.as_bytes();
    let mut names = Vec::new();
    let mut start = 0;
    while start < bytes.len() {
        if !identifier(bytes[start]) {
            start += 1;
            continue;
        }
        let end = (start..bytes.len())
            .find(|&at| !identifier(bytes[at]))
            .unwrap_or(bytes.len());
        let called = bytes.get(end) == Some(&b'(');
        let read_from_object = start > 0 && bytes[start - 1] == b'.';
        if (called || read_from_object) && !bytes[start].is_ascii_digit() {
            names.push(text[start..end].to_owned());
        }
        start = end;
    }
    names
}

fn is_identifier_like(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_alphanumeric() || c == '_')
}

fn is_dotted_module_string(text: &str) -> bool {
    text.contains('.') && text.split('.').all(is_identifier_like)
}

/// Summary of top-level statements in one Python module.
struct TopSummary {
    has_dunder_all: bool,
    has_main_guard: bool,
    is_facade: bool,
    mentions: HashSet<String>,
}

/// Returns `(alias, target)` when `expr` is an untyped `alias = target` identifier assignment
/// excluding `_` and dunder names such as `__all__`.
pub(super) fn pure_alias_assignment(expr: &Node<'_>) -> Option<(String, String)> {
    if expr.kind() != "assignment" || expr.field("type").is_some() {
        return None;
    }
    let left = expr.field("left")?;
    let right = expr.field("right")?;
    if left.kind() != "identifier" || right.kind() != "identifier" {
        return None;
    }
    let alias = left.text();
    if alias == "_" || (alias.starts_with("__") && alias.ends_with("__")) {
        return None;
    }
    Some((alias.into_owned(), right.text().into_owned()))
}

/// Inspects top-level statements for `__all__`, `__main__` guards, facade shape, and references
/// outside top-level function and class definitions.
fn inspect_top_level(module: &Node<'_>) -> TopSummary {
    let mut has_dunder_all = false;
    let mut has_main_guard = false;
    let mut has_reexport_import = false;
    let mut only_facade_items = true;
    let mut mentions = HashSet::new();

    for child in module.children() {
        let kind = child.kind();
        match kind.as_ref() {
            "comment" | "future_import_statement" => {}
            "import_statement" | "import_from_statement" => {
                has_reexport_import = true;
            }
            "function_definition"
            | "class_definition"
            | "decorated_definition"
            | "type_alias_statement" => only_facade_items = false,
            "expression_statement" => {
                collect_identifiers(&child, &mut mentions);
                let Some(expr) = child.named_children().next() else {
                    only_facade_items = false;
                    continue;
                };
                match expr.kind().as_ref() {
                    "string" => {}
                    "assignment" | "augmented_assignment"
                        if expr.field("left").is_some_and(|left| {
                            left.kind() == "identifier" && left.text() == "__all__"
                        }) =>
                    {
                        has_dunder_all = true;
                    }
                    _ if pure_alias_assignment(&expr).is_some() => {}
                    _ => {
                        only_facade_items = false;
                    }
                }
            }
            "if_statement" => {
                only_facade_items = false;
                if is_main_guard_if(&child) {
                    has_main_guard = true;
                }
                collect_identifiers(&child, &mut mentions);
            }
            _ => {
                if child.is_named() {
                    only_facade_items = false;
                    collect_identifiers(&child, &mut mentions);
                }
            }
        }
    }

    TopSummary {
        has_dunder_all,
        has_main_guard,
        is_facade: has_reexport_import && only_facade_items,
        mentions,
    }
}

fn collect_identifiers(node: &Node<'_>, into: &mut HashSet<String>) {
    for item in node.dfs() {
        if item.kind() == "identifier" {
            into.insert(item.text().into_owned());
        }
    }
}

fn is_main_guard_if(statement: &Node<'_>) -> bool {
    let Some(condition) = statement.field("condition") else {
        return false;
    };
    let mut saw_name = false;
    let mut saw_main = false;
    for node in condition.dfs() {
        if node.kind() == "identifier" && node.text() == "__name__" {
            saw_name = true;
        } else if node.kind() == "string_content" && node.text() == "__main__" {
            saw_main = true;
        }
    }
    saw_name && saw_main
}

/// The functions and classes at the top of the module in `root`.
pub(super) fn definitions(root: &Root) -> Vec<TopLevelDefinition> {
    root.root()
        .children()
        .filter_map(|item| {
            let decorated = item.kind() == "decorated_definition";
            let definition = if decorated {
                item.field("definition")?
            } else {
                item.clone()
            };
            let is_class = match definition.kind().as_ref() {
                "function_definition" => false,
                "class_definition" => true,
                _ => return None,
            };
            let name_node = definition.field("name")?;
            let name_id = name_node.node_id();
            let name = name_node.text().into_owned();
            let mut references = HashSet::new();
            for node in item.dfs() {
                if node.kind() == "identifier" && node.node_id() != name_id {
                    references.insert(node.text().into_owned());
                }
            }
            let parsed_params = if is_class {
                None
            } else {
                parse_parameters(&definition)
            };
            let thin_wrapper_callee = if is_class || decorated {
                None
            } else {
                thin_wrapper_target(&definition, &name, parsed_params.as_deref())
            };
            Some(TopLevelDefinition {
                name,
                line: node_line(&definition),
                decorated,
                parameters: parsed_params,
                references,
                thin_wrapper_callee,
            })
        })
        .collect()
}

/// Returns the wrapped callee name when `definition` is a single-statement call wrapper that
/// accepts at least one parameter and adds or rearranges arguments (not pure pass-through).
fn thin_wrapper_target(
    definition: &Node<'_>,
    fn_name: &str,
    parameters: Option<&[FunctionParameter]>,
) -> Option<String> {
    let params = parameters?;
    if params.is_empty() {
        return None;
    }
    let body = definition.field("body")?;
    let mut executable: Vec<Node<'_>> = Vec::new();
    let mut seen_code = false;
    for child in body.named_children() {
        if child.kind().contains("comment") {
            continue;
        }
        if !seen_code && crate::python_ast::is_docstring(&child) {
            seen_code = true;
            continue;
        }
        seen_code = true;
        executable.push(child);
    }
    let [only] = executable.as_slice() else {
        return None;
    };
    let call = match only.kind().as_ref() {
        "return_statement" | "expression_statement" => only.named_children().next()?,
        _ => return None,
    };
    if call.kind() != "call" {
        return None;
    }
    let callee_node = call.field("function")?;
    let callee = callee_node.text().into_owned();
    let callee_leaf = callee.rsplit('.').next().unwrap_or(&callee);
    if callee_leaf == fn_name {
        return None;
    }
    let arguments = call.field("arguments")?;
    if arguments.kind() != "argument_list" {
        return None;
    }
    let args: Vec<Node<'_>> = arguments
        .named_children()
        .filter(|arg| !arg.kind().contains("comment"))
        .collect();
    if args.is_empty() {
        return None;
    }
    let pure_forwarding = args.len() == params.len()
        && args.iter().zip(params.iter()).all(|(arg, param)| {
            (arg.kind() == "identifier" && arg.text() == param.name)
                || (arg.kind() == "keyword_argument"
                    && arg.field("name").is_some_and(|n| n.text() == param.name)
                    && arg
                        .field("value")
                        .is_some_and(|v| v.kind() == "identifier" && v.text() == param.name))
        });
    if pure_forwarding {
        return None;
    }
    Some(callee)
}

/// The parameters of the function `definition`. `None` when it takes `*args` or `**kwargs`.
fn parse_parameters(definition: &Node<'_>) -> Option<Vec<FunctionParameter>> {
    let mut parameters = Vec::new();
    let mut positional = true;
    for parameter in definition.field("parameters")?.children() {
        let (name, default) = match parameter.kind().as_ref() {
            "identifier" => (parameter.clone(), false),
            "typed_parameter" => {
                let name = parameter.child(0)?;
                if name.kind() != "identifier" {
                    return None;
                }
                (name, false)
            }
            "default_parameter" | "typed_default_parameter" => (parameter.field("name")?, true),
            "list_splat_pattern" | "dictionary_splat_pattern" => return None,
            "keyword_separator" => {
                positional = false;
                continue;
            }
            _ => continue,
        };
        parameters.push(FunctionParameter {
            name: name.text().into_owned(),
            default,
            positional,
        });
    }
    Some(parameters)
}

/// The text of `node` when it is a literal.
fn literal(node: &Node<'_>) -> Option<String> {
    let kind = node.kind();
    let number = |node: &Node<'_>| matches!(node.kind().as_ref(), "integer" | "float");
    let plain = matches!(
        kind.as_ref(),
        "integer" | "float" | "true" | "false" | "none"
    ) || (kind == "string" && crate::syntax::python_string_literal(node).is_some())
        || (kind == "unary_operator" && node.field("argument").is_some_and(|n| number(&n)));
    plain.then(|| node.text().into_owned())
}

fn parse_call(node: &Node<'_>) -> Option<ParsedCall> {
    let function = node.field("function")?;
    let name = match function.kind().as_ref() {
        "identifier" => function.text().into_owned(),
        "attribute" => function.field("attribute")?.text().into_owned(),
        _ => return None,
    };
    let mut call = ParsedCall {
        name,
        line: node_line(node),
        positional: Vec::new(),
        keywords: Vec::new(),
        splat: false,
    };
    let arguments = node.field("arguments")?;
    if arguments.kind() != "argument_list" {
        call.positional.push(None);
        return Some(call);
    }
    for argument in arguments.children().filter(Node::is_named) {
        match argument.kind().as_ref() {
            "comment" => {}
            "list_splat" | "dictionary_splat" => call.splat = true,
            "keyword_argument" => {
                let name = argument.field("name")?.text().into_owned();
                let value = argument.field("value").and_then(|value| literal(&value));
                call.keywords.push((name, value));
            }
            _ => call.positional.push(literal(&argument)),
        }
    }
    Some(call)
}
