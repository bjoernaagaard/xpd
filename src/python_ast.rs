//! Shared Python syntax tree query helpers.

use crate::names::{import_binding, is_bound, is_parameter_name};
use crate::syntax::Node;

/// The name at the left end of `node`, as `frame` in `frame.loc[rows].sum`.
pub(crate) fn root_name(node: &Node<'_>) -> Option<String> {
    match node.kind().as_ref() {
        "identifier" => Some(node.text().into_owned()),
        "attribute" => root_name(&node.field("object")?),
        "subscript" => root_name(&node.field("value")?),
        "call" => root_name(&node.field("function")?),
        "parenthesized_expression" => root_name(&node.child(1)?),
        _ => None,
    }
}

/// The last name of what `call` calls, as `groupby` in `frame.groupby(keys)`.
pub(crate) fn called_method_name(call: &Node<'_>) -> Option<String> {
    let function = call.field("function")?;
    match function.kind().as_ref() {
        "identifier" => Some(function.text().into_owned()),
        "attribute" => Some(function.field("attribute")?.text().into_owned()),
        _ => None,
    }
}

/// The names that the import statement `import` binds, each with the module or the name of a
/// module that it stands for. A relative import is left out.
pub(crate) fn imports_of(import: &Node<'_>) -> Vec<(String, String)> {
    let dotted = |name: &Node<'_>| -> Option<(String, Option<String>)> {
        match name.kind().as_ref() {
            "dotted_name" => Some((name.text().into_owned(), None)),
            "aliased_import" => Some((
                name.field("name")?.text().into_owned(),
                Some(name.field("alias")?.text().into_owned()),
            )),
            _ => None,
        }
    };
    let names = import
        .field_children("name")
        .filter_map(|name| dotted(&name));
    match import.kind().as_ref() {
        "import_statement" => names
            .map(|(module, alias)| {
                let package = module.split('.').next().unwrap_or(&module).to_owned();
                alias.map_or_else(
                    || (package.clone(), package.clone()),
                    |alias| (alias, module.clone()),
                )
            })
            .collect(),
        "import_from_statement" => {
            let module = (import.field("module_name"))
                .filter(|module| module.kind() == "dotted_name")
                .map(|module| module.text().into_owned());
            let Some(module) = module else {
                return Vec::new();
            };
            names
                .map(|(name, alias)| {
                    let full = format!("{module}.{name}");
                    (alias.unwrap_or(name), full)
                })
                .collect()
        }
        _ => Vec::new(),
    }
}

/// Whether `node` introduces a Python lexical scope (module, function, class, or lambda).
pub(crate) fn is_python_scope(node: &Node<'_>) -> bool {
    matches!(
        node.kind().as_ref(),
        "module" | "function_definition" | "class_definition" | "lambda"
    )
}

/// Nearest enclosing Python lexical scope ancestor of `node`.
pub(crate) fn enclosing_lexical_scope<'t>(node: &Node<'t>) -> Option<Node<'t>> {
    node.ancestors().find(is_python_scope)
}

struct LocalNodes<'t> {
    stack: Vec<Node<'t>>,
}

impl<'t> Iterator for LocalNodes<'t> {
    type Item = Node<'t>;

    fn next(&mut self) -> Option<Self::Item> {
        let node = self.stack.pop()?;
        if !is_python_scope(&node) {
            let start = self.stack.len();
            self.stack.extend(node.children());
            self.stack[start..].reverse();
        }
        Some(node)
    }
}

/// Iterates over syntax nodes belonging directly to the lexical scope `root`.
pub(crate) fn local_nodes<'t>(root: &Node<'t>) -> impl Iterator<Item = Node<'t>> {
    let mut stack = Vec::new();
    if is_python_scope(root) {
        stack.extend(root.children());
        stack.reverse();
    }
    LocalNodes { stack }
}

/// Extracts `(left, right)` from an `assignment` node.
pub(crate) fn assignments<'t>(node: &Node<'t>) -> Option<(Node<'t>, Node<'t>)> {
    (node.kind() == "assignment").then_some(())?;
    Some((node.field("left")?, node.field("right")?))
}

/// Returns the identifier text when `node` is an `identifier`.
pub(crate) fn identifier(node: &Node<'_>) -> Option<String> {
    (node.kind() == "identifier").then(|| node.text().into_owned())
}

/// Resolves a dotted attribute chain such as `pd.DataFrame` to its textual path.
pub(crate) fn dotted(node: &Node<'_>) -> Option<String> {
    match node.kind().as_ref() {
        "identifier" => identifier(node),
        "attribute" => Some(format!(
            "{}.{}",
            dotted(&node.field("object")?)?,
            node.field("attribute")?.text()
        )),
        _ => None,
    }
}

fn enclosing_import(node: &Node<'_>, name: &str) -> Option<String> {
    for scope in node.ancestors().filter(is_python_scope) {
        let mut imported: Option<(Node<'_>, String)> = None;
        let mut bound_import: Option<String> = None;
        for item in local_nodes(&scope) {
            match item.kind().as_ref() {
                "import_statement" | "import_from_statement" => {
                    for (bound, full) in imports_of(&item) {
                        if bound != name {
                            continue;
                        }
                        if let Some((_, prev)) = &imported {
                            if prev != &full {
                                return None;
                            }
                        } else {
                            imported = Some((item.clone(), full));
                        }
                    }
                }
                "function_definition" | "class_definition" => {
                    if item
                        .field("name")
                        .is_some_and(|defined| defined.text() == name)
                    {
                        return None;
                    }
                }
                "identifier"
                    if item.text() == name && (is_bound(&item) || is_parameter_name(&item)) =>
                {
                    let bound_full = import_binding(&item)?;
                    if let Some(prev) = &bound_import {
                        if prev != &bound_full {
                            return None;
                        }
                    } else {
                        bound_import = Some(bound_full);
                    }
                }
                _ => {}
            }
        }
        if let Some(bound_full) = bound_import
            && imported
                .as_ref()
                .is_none_or(|(_, full)| full != &bound_full)
        {
            return None;
        }
        if let Some((statement, full)) = imported {
            return (statement.range().start < node.range().start).then_some(full);
        }
    }
    None
}

/// Resolves the imported target of a `call` node's function expression.
pub(crate) fn resolved_call(node: &Node<'_>) -> Option<String> {
    resolved_name(&node.field("function")?)
}

/// Recognizes the supported import paths for Optuna's scikit-learn CV search.
pub(crate) fn is_optuna_search_cv(name: &str) -> bool {
    matches!(
        name,
        "optuna_integration.OptunaSearchCV"
            | "optuna_integration.sklearn.OptunaSearchCV"
            | "optuna.integration.OptunaSearchCV"
            | "optuna.integration.sklearn.OptunaSearchCV"
    )
}

/// Whether a resolved Python name belongs to the Optuna integration package or its compatibility module.
pub(crate) fn is_optuna_integration_symbol(name: &str) -> bool {
    name.starts_with("optuna_integration.") || name.starts_with("optuna.integration.")
}

/// Resolves an identifier or dotted attribute expression against enclosing imports.
pub(crate) fn resolved_name(node: &Node<'_>) -> Option<String> {
    let written = dotted(node)?;
    let (head, tail) = written.split_once('.').unwrap_or((&written, ""));
    let mut imported = enclosing_import(node, head)?;
    if !tail.is_empty() {
        imported.push('.');
        imported.push_str(tail);
    }
    Some(imported)
}

/// Returns the positional (non-keyword, non-comment) arguments of a Python `call`.
pub(crate) fn positional_call_args<'t>(call: &Node<'t>) -> Vec<Node<'t>> {
    call.field("arguments")
        .into_iter()
        .flat_map(|args| {
            args.named_children()
                .filter(|arg| !matches!(arg.kind().as_ref(), "keyword_argument" | "comment"))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Returns the receiver object of an attribute method `call`, as `model` in `model.fit(X)`.
pub(crate) fn call_receiver<'t>(call: &Node<'t>) -> Option<Node<'t>> {
    call.field("function")?.field("object")
}

/// Whether `node` is a docstring: the first named statement of a module, class or function body
/// holding only a string literal.
pub(crate) fn is_docstring(node: &Node<'_>) -> bool {
    if node.kind() != "expression_statement" || !is_docstring_expression(node) {
        return false;
    }
    let Some(parent) = node.parent() else {
        return false;
    };
    let is_doc_container = match parent.kind().as_ref() {
        "module" => true,
        "block" => parent.parent().is_some_and(|owner| {
            matches!(
                owner.kind().as_ref(),
                "class_definition" | "function_definition"
            )
        }),
        _ => false,
    };
    if !is_doc_container {
        return false;
    }
    parent
        .children()
        .find(|child| child.is_named() && !child.kind().contains("comment"))
        .is_some_and(|first| first.range() == node.range())
}

/// Whether `node` is the inner `string` literal of a module, class, or function docstring.
pub(crate) fn is_docstring_string(node: &Node<'_>) -> bool {
    node.kind() == "string" && node.parent().is_some_and(|parent| is_docstring(&parent))
}

/// Top-level Python module names imported anywhere in `root`.
pub(crate) fn imported_python_modules(root: &crate::syntax::Root) -> Vec<String> {
    let mut modules = Vec::new();
    for node in root.root().dfs() {
        match node.kind().as_ref() {
            "import_statement" => {
                for name in node.field_children("name") {
                    let target = if name.kind() == "aliased_import" {
                        name.field("name")
                    } else {
                        Some(name)
                    };
                    if let Some(target) = target
                        && let Some(top) = target.text().split('.').next()
                        && !top.is_empty()
                    {
                        modules.push(top.to_owned());
                    }
                }
            }
            "import_from_statement" => {
                if let Some(module) = node.field("module_name")
                    && let Some(top) = module.text().trim_start_matches('.').split('.').next()
                    && !top.is_empty()
                {
                    modules.push(top.to_owned());
                }
            }
            _ => {}
        }
    }
    modules
}

fn is_docstring_expression(statement: &Node<'_>) -> bool {
    let mut named = statement.named_children();
    let Some(mut value) = named.next() else {
        return false;
    };
    if named.next().is_some() {
        return false;
    }
    while value.kind() == "parenthesized_expression" {
        let inner = {
            let mut inside = value
                .named_children()
                .filter(|node| node.kind() != "comment");
            let Some(inner) = inside.next() else {
                return false;
            };
            if inside.next().is_some() {
                return false;
            }
            inner
        };
        value = inner;
    }
    matches!(value.kind().as_ref(), "string" | "concatenated_string")
}

/// Byte offset in a Python module where new module-level imports belong: immediately after the
/// leading import block, or after any leading shebang, encoding comment, module docstring, and
/// `from __future__` imports. Returns `None` if a preamble statement shares a line with code.
pub(crate) fn module_import_insertion_offset(
    root: &crate::syntax::Root,
    src: &str,
) -> Option<usize> {
    let clean_line_end = |byte: usize| -> Option<usize> {
        let next_nl = src[byte..].find('\n').map_or(src.len(), |d| byte + d);
        let rest = src[byte..next_nl].trim_start();
        if rest.is_empty() || rest.starts_with('#') {
            Some(if next_nl < src.len() {
                next_nl + 1
            } else {
                src.len()
            })
        } else {
            None
        }
    };
    let mut after_preamble = if src.starts_with('\u{feff}') { 3 } else { 0 };
    let mut after_imports: Option<usize> = None;
    let mut saw_non_comment = false;
    for child in root.root().children() {
        let kind = child.kind();
        match &*kind {
            "comment" => {
                if !saw_non_comment && after_imports.is_none() {
                    let text = child.text();
                    if (text.starts_with("#!") || text.contains("coding"))
                        && let Some(end) = clean_line_end(child.range().end)
                    {
                        after_preamble = end;
                    }
                }
            }
            "expression_statement" if !saw_non_comment && is_docstring_expression(&child) => {
                saw_non_comment = true;
                after_preamble = clean_line_end(child.range().end)?;
            }
            "future_import_statement" => {
                saw_non_comment = true;
                after_preamble = clean_line_end(child.range().end)?;
            }
            "import_statement" | "import_from_statement" => {
                saw_non_comment = true;
                let Some(end) = clean_line_end(child.range().end) else {
                    break;
                };
                after_imports = Some(end);
            }
            _ => break,
        }
    }
    Some(after_imports.unwrap_or(after_preamble))
}
