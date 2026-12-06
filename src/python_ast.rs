//! Shared Python syntax tree query helpers for ledger surveys.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::names::{import_binding, is_bound, is_parameter_name};
use crate::syntax::{Node, Root};

enum ScopeEntry {
    Shadowed,
    Imported { stmt_start: usize, full: String },
}

#[derive(Default)]
struct TempScopeEntry {
    shadowed: bool,
    imported: Option<(usize, String)>,
    bound_import: Option<String>,
}

/// Per-file lexical import table built in a single `O(N)` pass for `O(1)` symbol resolution.
pub(crate) struct PythonScopeIndex {
    source_ptr: usize,
    source_len: usize,
    root_id: usize,
    scopes: HashMap<usize, HashMap<String, ScopeEntry>>,
}

impl PythonScopeIndex {
    /// Builds a lexical scope and import index for one parsed Python module.
    pub(crate) fn build(root: &Root) -> Self {
        let mut scopes = HashMap::new();
        let top = root.root();
        let mut queue = vec![top.clone()];
        while let Some(scope) = queue.pop() {
            let mut entries: HashMap<String, TempScopeEntry> = HashMap::new();
            for item in local_nodes(&scope) {
                if is_python_scope(&item) {
                    queue.push(item.clone());
                }
                match item.kind().as_ref() {
                    "import_statement" | "import_from_statement" => {
                        let stmt_start = item.range().start;
                        for (bound, full) in imports_of(&item) {
                            let entry = entries.entry(bound).or_default();
                            if entry.shadowed {
                                continue;
                            }
                            if let Some((_, prev)) = &entry.imported {
                                if prev != &full {
                                    entry.shadowed = true;
                                }
                            } else {
                                entry.imported = Some((stmt_start, full));
                            }
                        }
                    }
                    "function_definition" | "class_definition" => {
                        if let Some(defined) = item.field("name") {
                            entries
                                .entry(defined.text().into_owned())
                                .or_default()
                                .shadowed = true;
                        }
                    }
                    "identifier" if is_bound(&item) || is_parameter_name(&item) => {
                        let entry = entries.entry(item.text().into_owned()).or_default();
                        if entry.shadowed {
                            continue;
                        }
                        match import_binding(&item) {
                            None => entry.shadowed = true,
                            Some(bound_full) => {
                                if let Some(prev) = &entry.bound_import {
                                    if prev != &bound_full {
                                        entry.shadowed = true;
                                    }
                                } else {
                                    entry.bound_import = Some(bound_full);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            let finalized: HashMap<String, ScopeEntry> = entries
                .into_iter()
                .filter_map(|(name, entry)| {
                    if entry.shadowed {
                        return Some((name, ScopeEntry::Shadowed));
                    }
                    if let Some(bound_full) = entry.bound_import {
                        return match entry.imported {
                            Some((stmt_start, full)) if full == bound_full => {
                                Some((name, ScopeEntry::Imported { stmt_start, full }))
                            }
                            _ => Some((name, ScopeEntry::Shadowed)),
                        };
                    }
                    entry
                        .imported
                        .map(|(stmt_start, full)| (name, ScopeEntry::Imported { stmt_start, full }))
                })
                .collect();
            if !finalized.is_empty() {
                scopes.insert(scope.node_id(), finalized);
            }
        }
        Self {
            source_ptr: root.source().as_ptr().addr(),
            source_len: root.source().len(),
            root_id: top.node_id(),
            scopes,
        }
    }

    fn matches(&self, node: &Node<'_>) -> bool {
        let root = node.root();
        root.source().as_ptr().addr() == self.source_ptr
            && root.source().len() == self.source_len
            && root.root().node_id() == self.root_id
    }

    fn enclosing_import(&self, node: &Node<'_>, name: &str) -> Option<String> {
        for scope in node.ancestors().filter(is_python_scope) {
            if let Some(entry) = self.scopes.get(&scope.node_id()).and_then(|s| s.get(name)) {
                return match entry {
                    ScopeEntry::Shadowed => None,
                    ScopeEntry::Imported { stmt_start, full } => {
                        (*stmt_start < node.range().start).then(|| full.clone())
                    }
                };
            }
        }
        None
    }
}

thread_local! {
    static ACTIVE_SCOPE_INDEX: RefCell<Option<Rc<PythonScopeIndex>>> = const { RefCell::new(None) };
}

struct ScopeIndexGuard {
    previous: Option<Rc<PythonScopeIndex>>,
}

impl Drop for ScopeIndexGuard {
    fn drop(&mut self) {
        ACTIVE_SCOPE_INDEX.with(|slot| {
            *slot.borrow_mut() = self.previous.take();
        });
    }
}

/// Runs `visit` with `index` installed for `O(1)` `resolved_call` and `resolved_name` lookups.
pub(crate) fn with_scope_index<T>(root: &Root, visit: impl FnOnce() -> T) -> T {
    let index = Rc::new(PythonScopeIndex::build(root));
    let previous = ACTIVE_SCOPE_INDEX.with(|slot| slot.borrow_mut().replace(index));
    let _guard = ScopeIndexGuard { previous };
    visit()
}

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
pub(crate) fn enclosing_scope<'t>(node: &Node<'t>) -> Option<Node<'t>> {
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

/// Builds a dotted scope-qualified name for `name` using its enclosing function and class scopes.
pub(crate) fn scope_qualified_name(node: &Node<'_>, name: &str) -> String {
    let mut names: Vec<_> = node
        .ancestors()
        .filter(is_python_scope)
        .filter_map(|parent| parent.field("name").map(|name| name.text().into_owned()))
        .collect();
    names.reverse();
    names.push(name.to_owned());
    names.join(".")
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

fn dotted(node: &Node<'_>) -> Option<String> {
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
    if let Some(found) = ACTIVE_SCOPE_INDEX.with(|slot| {
        let guard = slot.borrow();
        let index = guard.as_ref()?;
        index
            .matches(node)
            .then(|| index.enclosing_import(node, name))
    }) {
        return found;
    }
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

/// Recognizes CV search estimators whose fit receives the model input as X.
pub(crate) fn is_cv_search_estimator(name: &str) -> bool {
    is_optuna_search_cv(name)
        || matches!(
            name,
            "sklearn.model_selection.GridSearchCV"
                | "sklearn.model_selection.RandomizedSearchCV"
                | "sklearn.model_selection.HalvingGridSearchCV"
                | "sklearn.model_selection.HalvingRandomSearchCV"
                | "skfolio.model_selection.OnlineGridSearch"
                | "skfolio.model_selection.OnlineRandomizedSearch"
        )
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
    if node.kind() != "expression_statement" {
        return false;
    }
    let mut named = node.children().filter(Node::is_named);
    if named.next().is_none_or(|child| child.kind() != "string") || named.next().is_some() {
        return false;
    }
    let Some(parent) = node.parent() else {
        return false;
    };
    if !matches!(parent.kind().as_ref(), "block" | "module") {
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

/// Whether a parsed Python module imports `dspy` or any `dspy.*` submodule.
pub(crate) fn file_imports_dspy(root: &Node<'_>) -> bool {
    root.dfs().any(|node| {
        matches!(
            node.kind().as_ref(),
            "import_statement" | "import_from_statement"
        ) && imports_of(&node)
            .into_iter()
            .any(|(_, target)| target == "dspy" || target.starts_with("dspy."))
    })
}

/// Whether raw Python source text imports `dspy` or any `dspy.*` submodule.
pub(crate) fn imports_dspy(text: &str) -> bool {
    if !text.contains("dspy") {
        return false;
    }
    let parsed = crate::syntax::parse(text);
    file_imports_dspy(&parsed.root())
}
