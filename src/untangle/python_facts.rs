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
    /// Attribute names read on non-`self` objects across this module.
    #[serde(default)]
    pub(super) external_attr_reads: HashSet<String>,
    /// Unread `__init__` parameter candidates assigned once to `self.<attr>`.
    #[serde(default)]
    pub(super) unread_init_candidates: Vec<UnreadInitCandidate>,
    /// Attribute names read on `self` inside each top-level class.
    #[serde(default)]
    pub(super) class_self_reads: HashMap<String, HashSet<String>>,
    /// Direct superclass leaf names declared by each top-level class.
    #[serde(default)]
    pub(super) class_bases: Vec<(String, Vec<String>)>,
    /// Module-level `name = mod.attr` assignments that may alias another workspace module's symbol.
    #[serde(default)]
    pub(super) dotted_aliases: Vec<DottedAliasCandidate>,
    /// One-based lines of top-level non-`__future__`/non-`warnings` imports when the module body
    /// contains only re-export imports, `__all__`, aliases, `pass`, or `warnings.warn`.
    #[serde(default)]
    pub(super) compat_reexport_import_lines: Option<Vec<usize>>,
    /// Methods and functions whose whole body forwards to a function or class of this module.
    #[serde(default)]
    pub(super) forwarders: Vec<super::forwarders::Forwarder>,
}

impl ModuleFacts {
    /// Whether the module exports `name`: listed in a static `__all__`, or public in a module
    /// without `__all__`. A dynamic `__all__` exports nothing this analysis can prove.
    pub(super) fn exports(&self, name: &str) -> bool {
        match &self.static_all {
            Some(names) => names.iter().any(|exported| exported == name),
            None => !self.has_dunder_all && !name.starts_with('_'),
        }
    }
}

/// One top-level untyped `left = module_binding.attr` assignment candidate.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct DottedAliasCandidate {
    pub(super) left: String,
    pub(super) module_binding: String,
    pub(super) attr: String,
    pub(super) line: usize,
}

/// One `__init__` parameter stored on `self.<attr>` and never read inside its class.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct UnreadInitCandidate {
    pub(super) class_name: String,
    pub(super) param: String,
    pub(super) attr: String,
    pub(super) line: usize,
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
    /// Whether this top-level definition carries `@overload` or a route/CLI/tool decorator.
    #[serde(default)]
    pub(super) route_or_overload_decorated: bool,
    /// Executable statements in the body of a plain function, without its docstring. `None` for
    /// a class and for a generator, whose body cannot move to a call site.
    #[serde(default)]
    pub(super) body_statements: Option<usize>,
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
    /// The first line of the statement that holds the call, where an edit of the call begins.
    #[serde(default)]
    pub(super) statement_line: usize,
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

/// Counts executable Python statements under `root`, skipping comments and docstrings.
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
        external_attr_reads: HashSet::new(),
        unread_init_candidates: Vec::new(),
        class_self_reads: HashMap::new(),
        class_bases: Vec::new(),
        dotted_aliases: top_summary.dotted_aliases,
        compat_reexport_import_lines: top_summary.compat_reexport_import_lines,
        forwarders: super::forwarders::forwarders(&module_root),
    };
    let class_init = extract_class_init_facts(&module_root, zone);
    facts.unread_init_candidates = class_init.candidates;
    facts.class_self_reads = class_init.self_reads;
    facts.class_bases = class_init.bases;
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
                collect_string_facts(&node.text(), &mut facts.quoted, &mut facts.quoted_modules);
            }
            "function_definition" => {
                if let Some(name) = node.field("name") {
                    facts.function_names.push(name.text().into_owned());
                }
            }
            "call" => facts.calls.extend(parse_call(&node)),
            "attribute" => {
                if let (Some(obj), Some(attr)) = (node.field("object"), node.field("attribute"))
                    && !(obj.kind() == "identifier" && obj.text() == "self")
                    && !is_assignment_lhs(&node)
                {
                    facts.external_attr_reads.insert(attr.text().into_owned());
                }
            }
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
    findings.extend(super::package_cycles::package_cycles(&graph));
    findings.extend(super::facade_bypass::bypassed_package_facades(modules));
    findings.extend(graph.orphaned(entry_points, &project));
    findings.extend(graph.single_use(entry_points));
    findings.extend(project.unreferenced(entry_points));
    findings.extend(project.single_use_wrappers(entry_points));
    findings.extend(project.single_use_helpers(entry_points));
    findings.extend(super::forwarders::dual_surface_forwarders(modules));
    findings.extend(super::reexport::private_import_reexport_findings(
        modules, &graph,
    ));
    findings.extend(super::reexport::intra_package_private_import_findings(
        modules,
    ));
    findings.extend(super::reexport::dotted_symbol_alias_findings(modules));
    findings.extend(graph.reexport_compat_modules(entry_points));
    findings.extend(project.colliding_exports());
    findings.extend(project.unread_init_params(entry_points));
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

fn collect_string_facts(
    content: &str,
    quoted: &mut HashSet<String>,
    quoted_modules: &mut HashSet<String>,
) {
    let trimmed = content.trim_start_matches('.');
    if is_identifier_like(trimmed) {
        quoted.insert(trimmed.to_owned());
    } else if let Some((module, attr)) = trimmed.split_once(':')
        && (is_dotted_module_string(module) || is_identifier_like(module))
        && (is_dotted_module_string(attr) || is_identifier_like(attr))
    {
        quoted_modules.insert(module.to_owned());
        if let Some(stem) = module.rsplit('.').next() {
            quoted.insert(stem.to_owned());
        }
        if let Some(root_attr) = attr.split('.').next() {
            quoted.insert(root_attr.to_owned());
        }
    } else if is_dotted_module_string(trimmed) {
        quoted_modules.insert(trimmed.to_owned());
        if let Some(leaf) = trimmed.rsplit('.').next() {
            quoted.insert(leaf.to_owned());
        }
    }
    quoted.extend(names_used_as_code(content));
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
    compat_reexport_import_lines: Option<Vec<usize>>,
    dotted_aliases: Vec<DottedAliasCandidate>,
    mentions: HashSet<String>,
}

/// Returns a `DottedAliasCandidate` when `expr` is an untyped `left = mod.attr` assignment
/// excluding `_`-prefixed names and `UPPER_CASE` constants.
fn dotted_alias_candidate(expr: &Node<'_>) -> Option<DottedAliasCandidate> {
    if expr.kind() != "assignment" || expr.field("type").is_some() {
        return None;
    }
    let left = expr.field("left")?;
    let right = expr.field("right")?;
    if left.kind() != "identifier" || right.kind() != "attribute" {
        return None;
    }
    let left_text = left.text();
    if left_text.starts_with('_')
        || left_text
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    {
        return None;
    }
    let obj = right.field("object")?;
    let attr = right.field("attribute")?;
    if obj.kind() != "identifier" || attr.kind() != "identifier" {
        return None;
    }
    Some(DottedAliasCandidate {
        left: left_text.into_owned(),
        module_binding: obj.text().into_owned(),
        attr: attr.text().into_owned(),
        line: node_line(expr),
    })
}

fn is_warnings_import(stmt: &Node<'_>) -> bool {
    match stmt.kind().as_ref() {
        "import_statement" => {
            let names: Vec<Node<'_>> = stmt.field_children("name").collect();
            !names.is_empty() && names.iter().all(|n| n.text() == "warnings")
        }
        "import_from_statement" => stmt
            .field("module_name")
            .is_some_and(|m| m.text() == "warnings"),
        _ => false,
    }
}

fn is_warn_call_expr(expr: &Node<'_>) -> bool {
    expr.kind() == "call"
        && expr.field("function").is_some_and(|func| {
            (func.kind() == "identifier" && func.text() == "warn")
                || (func.kind() == "attribute"
                    && func
                        .field("attribute")
                        .is_some_and(|attr| attr.text() == "warn"))
        })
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
    let mut only_compat_items = true;
    let mut reexport_import_lines = Vec::new();
    let mut dotted_aliases = Vec::new();
    let mut mentions = HashSet::new();

    for child in module.children() {
        match child.kind().as_ref() {
            "comment" | "future_import_statement" => {}
            "pass_statement" => only_facade_items = false,
            "import_statement" | "import_from_statement" => {
                has_reexport_import = true;
                if !is_warnings_import(&child) {
                    reexport_import_lines.push(node_line(&child));
                }
            }
            "function_definition"
            | "class_definition"
            | "decorated_definition"
            | "type_alias_statement" => {
                only_facade_items = false;
                only_compat_items = false;
            }
            "expression_statement" => {
                collect_identifiers(&child, &mut mentions);
                let Some(expr) = child.named_children().next() else {
                    only_facade_items = false;
                    only_compat_items = false;
                    continue;
                };
                if let Some(cand) = dotted_alias_candidate(&expr) {
                    dotted_aliases.push(cand);
                    only_facade_items = false;
                    continue;
                }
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
                    _ if is_warn_call_expr(&expr) => {
                        only_facade_items = false;
                    }
                    _ => {
                        only_facade_items = false;
                        only_compat_items = false;
                    }
                }
            }
            "if_statement" => {
                only_facade_items = false;
                only_compat_items = false;
                if is_main_guard_if(&child) {
                    has_main_guard = true;
                }
                collect_identifiers(&child, &mut mentions);
            }
            _ => {
                if child.is_named() {
                    only_facade_items = false;
                    only_compat_items = false;
                    collect_identifiers(&child, &mut mentions);
                }
            }
        }
    }

    TopSummary {
        has_dunder_all,
        has_main_guard,
        is_facade: has_reexport_import && only_facade_items,
        compat_reexport_import_lines: (!reexport_import_lines.is_empty() && only_compat_items)
            .then_some(reexport_import_lines),
        dotted_aliases,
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
            let route_or_overload_decorated = decorated && has_route_or_overload_decorator(&item);
            let body_statements = if is_class {
                None
            } else {
                definition.field("body").and_then(|body| {
                    let generator = body.dfs().any(|node| node.kind() == "yield");
                    (!generator).then(|| count_module_statements(&body))
                })
            };
            Some(TopLevelDefinition {
                name,
                line: node_line(&definition),
                decorated,
                parameters: parsed_params,
                references,
                thin_wrapper_callee,
                route_or_overload_decorated,
                body_statements,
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
    let statement = std::iter::once(node.clone())
        .chain(node.ancestors())
        .find(|item| {
            item.parent()
                .is_some_and(|parent| matches!(parent.kind().as_ref(), "module" | "block"))
        });
    let mut call = ParsedCall {
        name,
        line: node_line(node),
        statement_line: statement
            .as_ref()
            .map_or_else(|| node_line(node), node_line),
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

const EXCLUDED_INIT_BASES: &[&str] = &[
    "ABC",
    "ABCMeta",
    "BaseEstimator",
    "BaseException",
    "BaseModel",
    "BaseSettings",
    "ClassifierMixin",
    "ClusterMixin",
    "Enum",
    "Exception",
    "Flag",
    "Generic",
    "IntEnum",
    "IntFlag",
    "IsolatedAsyncioTestCase",
    "Meta",
    "NamedTuple",
    "Namespace",
    "Protocol",
    "RegressorMixin",
    "RootModel",
    "Signature",
    "SimpleNamespace",
    "StrEnum",
    "TestCase",
    "TransformerMixin",
    "TypedDict",
    "UserDict",
    "UserList",
    "UserString",
    "Warning",
    "bytes",
    "dict",
    "float",
    "int",
    "list",
    "object",
    "set",
    "str",
    "tuple",
];

const ROUTE_DECORATOR_ATTRS: &[&str] = &[
    "api_route",
    "callback",
    "command",
    "delete",
    "exception_handler",
    "field_validator",
    "fixture",
    "get",
    "head",
    "hookimpl",
    "job",
    "listener",
    "middleware",
    "model_validator",
    "on_event",
    "options",
    "patch",
    "post",
    "prompt",
    "put",
    "register",
    "resource",
    "route",
    "singledispatch",
    "task",
    "tool",
    "validator",
    "websocket",
];

/// Whether `decorated` carries `@overload` or a route, CLI, tool, or registration decorator.
fn has_route_or_overload_decorator(decorated: &Node<'_>) -> bool {
    for child in decorated.children() {
        if child.kind() != "decorator" {
            continue;
        }
        let Some(expr) = child.named_children().next() else {
            continue;
        };
        let target = if expr.kind() == "call" {
            let Some(func) = expr.field("function") else {
                continue;
            };
            func
        } else {
            expr
        };
        let leaf = match target.kind().as_ref() {
            "identifier" => target.text(),
            "attribute" => match target.field("attribute") {
                Some(attr) => attr.text(),
                None => continue,
            },
            _ => continue,
        };
        if leaf == "overload" || ROUTE_DECORATOR_ATTRS.contains(&leaf.as_ref()) {
            return true;
        }
    }
    false
}

/// Whether `node` is an attribute name (`obj.<node>`) or keyword argument label (`f(<node>=...)`).
fn is_attr_or_kwarg_label(node: &Node<'_>) -> bool {
    node.parent()
        .is_some_and(|parent| match parent.kind().as_ref() {
            "attribute" => parent
                .field("attribute")
                .is_some_and(|attr| attr.range() == node.range()),
            "keyword_argument" => parent
                .field("name")
                .is_some_and(|name| name.range() == node.range()),
            _ => false,
        })
}

/// Whether `node` sits on the write target side of an assignment statement.
fn is_assignment_lhs(node: &Node<'_>) -> bool {
    let mut current = node.clone();
    while let Some(parent) = current.parent() {
        match parent.kind().as_ref() {
            "assignment" | "augmented_assignment" => {
                return parent
                    .field("left")
                    .is_some_and(|left| left.range() == current.range());
            }
            "pattern_list" | "tuple_pattern" | "list_pattern" | "parenthesized_expression" => {
                current = parent;
            }
            _ => return false,
        }
    }
    false
}

/// Extracts direct superclass leaf names from a `class_definition` node.
fn class_base_names(class_node: &Node<'_>) -> Vec<String> {
    let Some(supers) = class_node.field("superclasses") else {
        return Vec::new();
    };
    let mut bases = Vec::new();
    for child in supers.named_children() {
        let base_expr = if child.kind() == "subscript" {
            match child.field("value") {
                Some(v) => v,
                None => continue,
            }
        } else {
            child
        };
        let leaf = match base_expr.kind().as_ref() {
            "identifier" => base_expr.text().into_owned(),
            "attribute" => match base_expr.field("attribute") {
                Some(attr) => attr.text().into_owned(),
                None => continue,
            },
            _ => continue,
        };
        bases.push(leaf);
    }
    bases
}

/// Whether `class_node` reads attributes reflectively or implements estimator parameter reflection.
fn class_uses_reflection(class_node: &Node<'_>, body: &Node<'_>) -> bool {
    for member in body.named_children() {
        let def = if member.kind() == "decorated_definition" {
            match member.field("definition") {
                Some(inner) => inner,
                None => continue,
            }
        } else {
            member
        };
        if def.kind() == "function_definition"
            && def.field("name").is_some_and(|n| {
                matches!(
                    n.text().as_ref(),
                    "get_params" | "set_params" | "__getattr__" | "__getattribute__" | "__dir__"
                )
            })
        {
            return true;
        }
    }
    for node in class_node.dfs() {
        match node.kind().as_ref() {
            "identifier"
                if matches!(
                    node.text().as_ref(),
                    "vars" | "getattr" | "setattr" | "hasattr" | "asdict" | "fields"
                ) =>
            {
                return true;
            }
            "attribute"
                if node
                    .field("attribute")
                    .is_some_and(|a| matches!(a.text().as_ref(), "__dict__" | "__slots__")) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// Extracted per-class `__init__` unread-param candidates, `self` attribute reads, and base names.
struct ClassInitFacts {
    candidates: Vec<UnreadInitCandidate>,
    self_reads: HashMap<String, HashSet<String>>,
    bases: Vec<(String, Vec<String>)>,
}

/// Extracts per-class `__init__` candidates, `self` attribute reads, and base names in `module`.
fn extract_class_init_facts(module: &Node<'_>, zone: Zone) -> ClassInitFacts {
    let mut candidates = Vec::new();
    let mut self_reads_by_class = HashMap::new();
    let mut class_bases = Vec::new();

    for child in module.children() {
        let decorated = child.kind() == "decorated_definition";
        let class_node = if decorated {
            let Some(def) = child.field("definition") else {
                continue;
            };
            def
        } else {
            child
        };
        if class_node.kind() != "class_definition" {
            continue;
        }
        let Some(class_name) = class_node.field("name").map(|n| n.text().into_owned()) else {
            continue;
        };
        let bases = class_base_names(&class_node);
        class_bases.push((class_name.clone(), bases.clone()));

        let mut self_reads = HashSet::new();
        for node in class_node.dfs() {
            if node.kind() == "attribute"
                && let (Some(obj), Some(attr)) = (node.field("object"), node.field("attribute"))
                && obj.kind() == "identifier"
                && obj.text() == "self"
                && !is_assignment_lhs(&node)
            {
                self_reads.insert(attr.text().into_owned());
            }
        }
        if zone == Zone::Production
            && !decorated
            && !bases
                .iter()
                .any(|base| EXCLUDED_INIT_BASES.contains(&base.as_str()))
            && let Some(body) = class_node.field("body")
            && !class_uses_reflection(&class_node, &body)
        {
            collect_unread_init_for_class(&class_name, &body, &self_reads, &mut candidates);
        }
        self_reads_by_class.insert(class_name, self_reads);
    }

    ClassInitFacts {
        candidates,
        self_reads: self_reads_by_class,
        bases: class_bases,
    }
}

/// Collects `__init__` parameters assigned once to `self.<attr>` and never read in the class.
fn collect_unread_init_for_class(
    class_name: &str,
    body: &Node<'_>,
    self_reads: &HashSet<String>,
    out: &mut Vec<UnreadInitCandidate>,
) {
    let mut init_fn: Option<Node<'_>> = None;
    let mut has_other_method = false;
    for member in body.named_children() {
        let def = if member.kind() == "decorated_definition" {
            let Some(inner) = member.field("definition") else {
                continue;
            };
            inner
        } else {
            member
        };
        if def.kind() != "function_definition" {
            continue;
        }
        let Some(name) = def.field("name").map(|n| n.text().into_owned()) else {
            continue;
        };
        if name == "__init__" {
            init_fn = Some(def);
        } else if !(name.starts_with("__") && name.ends_with("__")) {
            has_other_method = true;
        }
    }
    let Some(init_node) = init_fn else {
        return;
    };
    if !has_other_method {
        return;
    }
    let Some(parsed_params) = parse_parameters(&init_node) else {
        return;
    };
    let init_params: HashSet<String> = parsed_params
        .into_iter()
        .map(|p| p.name)
        .filter(|name| name != "self" && !name.starts_with('_'))
        .collect();
    if init_params.is_empty() {
        return;
    }
    let Some(init_body) = init_node.field("body") else {
        return;
    };
    let mut param_reads: HashMap<String, usize> = HashMap::new();
    for node in init_body.dfs() {
        if node.kind() == "identifier"
            && init_params.contains(node.text().as_ref())
            && !is_assignment_lhs(&node)
            && !is_attr_or_kwarg_label(&node)
        {
            *param_reads.entry(node.text().into_owned()).or_default() += 1;
        }
    }
    for stmt in init_body.named_children() {
        if stmt.kind() != "expression_statement" {
            continue;
        }
        let Some(assign) = stmt.named_children().next() else {
            continue;
        };
        if assign.kind() != "assignment" {
            continue;
        }
        let (Some(left), Some(right)) = (assign.field("left"), assign.field("right")) else {
            continue;
        };
        if left.kind() != "attribute" || right.kind() != "identifier" {
            continue;
        }
        let (Some(obj), Some(attr)) = (left.field("object"), left.field("attribute")) else {
            continue;
        };
        if obj.kind() != "identifier" || obj.text() != "self" {
            continue;
        }
        let param = right.text();
        let attr_name = attr.text();
        if init_params.contains(param.as_ref())
            && param_reads.get(param.as_ref()).copied() == Some(1)
            && !self_reads.contains(attr_name.as_ref())
        {
            out.push(UnreadInitCandidate {
                class_name: class_name.to_owned(),
                param: param.into_owned(),
                attr: attr_name.into_owned(),
                line: node_line(&assign),
            });
        }
    }
}
