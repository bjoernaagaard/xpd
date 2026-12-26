//! `untangle/inline-project-helper` for multi-statement validators listed under
//! `[tool.xpd.untangle] preferred-helpers` (dynd/xpd#121).
//!
//! A validator's guard signature for one parameter is the set of conditions under which it
//! raises: every `or` operand of an `if` test whose block ends in `raise`, in negation normal
//! form with the checked value as a hole. The value is the parameter itself, any name assigned
//! from `np.asarray`/`np.array` of it, and any name assigned from a call that takes it. A call
//! that takes the value adds the callee's signature for that argument. A function whose
//! signature for one parameter holds every guard of a preferred helper repeats the helper.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::inline_helpers::{
    Connective, Form, Tree, form, form_key, form_reads_hole, parameter_names,
};
use crate::syntax::Node;

/// The fewest guards a preferred helper needs before the rule matches it.
const HELPER_GUARDS: usize = 2;
/// How many call levels a signature follows.
const CALL_DEPTH: usize = 4;
/// Calls that convert an array-like without checking it.
const CONVERSIONS: &[&str] = &["asarray", "array", "asanyarray", "ascontiguousarray"];
/// Built-in callables that a bare unimported call must not resolve to a project validator.
const PYTHON_BUILTINS: &[&str] = &[
    "abs",
    "all",
    "any",
    "ascii",
    "bin",
    "bool",
    "bytearray",
    "bytes",
    "callable",
    "chr",
    "complex",
    "dict",
    "dir",
    "divmod",
    "enumerate",
    "eval",
    "exec",
    "filter",
    "float",
    "format",
    "frozenset",
    "getattr",
    "hasattr",
    "hash",
    "hex",
    "id",
    "input",
    "int",
    "isinstance",
    "issubclass",
    "iter",
    "len",
    "list",
    "map",
    "max",
    "memoryview",
    "min",
    "next",
    "object",
    "oct",
    "open",
    "ord",
    "pow",
    "print",
    "range",
    "repr",
    "reversed",
    "round",
    "set",
    "setattr",
    "slice",
    "sorted",
    "str",
    "sum",
    "super",
    "tuple",
    "type",
    "vars",
    "zip",
];

/// How a call passes the checked value: by position or by keyword.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Argument {
    At(usize),
    Named(String),
}

/// A call target that may resolve to a project validator function.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum CalleeTarget {
    Bare(String),
    Imported {
        relative: usize,
        module: String,
        name: String,
    },
}

/// A `from <module> import *` directive in scope for a validator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StarImport {
    relative: usize,
    module: String,
}

/// What one function checks about one parameter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Checked {
    param: String,
    line: usize,
    guards: BTreeSet<String>,
    calls: Vec<(CalleeTarget, Argument)>,
}

/// The checks of one function or method.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Validator {
    /// The bare name of a module-level function, or `Class.method`.
    name: String,
    module_level: bool,
    params: Vec<String>,
    checked: Vec<Checked>,
    #[serde(default)]
    star_imports: Vec<StarImport>,
}

/// One function that repeats a preferred helper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidatorCopy {
    pub(crate) path: String,
    pub(crate) line: usize,
    pub(crate) helper: String,
    pub(crate) message: String,
}

enum ImportBinding {
    Module {
        relative: usize,
        module: String,
    },
    Symbol {
        relative: usize,
        module: String,
        name: String,
    },
}

impl ImportBinding {
    fn as_symbol_target(&self) -> Option<CalleeTarget> {
        match self {
            Self::Symbol {
                relative,
                module,
                name,
            } => Some(CalleeTarget::Imported {
                relative: *relative,
                module: module.clone(),
                name: name.clone(),
            }),
            Self::Module { .. } => None,
        }
    }
}

struct FileScope {
    imports: BTreeMap<String, ImportBinding>,
    star_imports: Vec<StarImport>,
    non_validator_globals: BTreeSet<String>,
}

fn join_dotted(prefix: &str, suffix: &str) -> String {
    if prefix.is_empty() {
        suffix.to_owned()
    } else if suffix.is_empty() {
        prefix.to_owned()
    } else {
        format!("{prefix}.{suffix}")
    }
}

fn parse_from_module(stmt: &Node<'_>) -> Option<(usize, String)> {
    let module = stmt.field("module_name")?;
    if module.kind() != "relative_import" {
        return Some((0, module.text().into_owned()));
    }
    let dots = module.child(0).map_or(1, |prefix| prefix.text().len());
    let named = module
        .children()
        .find(|child| child.kind() == "dotted_name")
        .map_or_else(String::new, |node| node.text().into_owned());
    Some((dots, named))
}

fn record_import_stmt(
    stmt: &Node<'_>,
    imports: &mut BTreeMap<String, ImportBinding>,
    star_imports: &mut Vec<StarImport>,
) {
    match &*stmt.kind() {
        "import_statement" => {
            for item in stmt.field_children("name") {
                if item.kind() == "aliased_import" {
                    if let (Some(orig), Some(alias)) = (item.field("name"), item.field("alias")) {
                        imports.insert(
                            alias.text().into_owned(),
                            ImportBinding::Module {
                                relative: 0,
                                module: orig.text().into_owned(),
                            },
                        );
                    }
                } else {
                    let full = item.text();
                    if let Some(root) = full.split('.').next()
                        && !root.is_empty()
                    {
                        imports.insert(
                            root.to_owned(),
                            ImportBinding::Module {
                                relative: 0,
                                module: root.to_owned(),
                            },
                        );
                    }
                }
            }
        }
        "import_from_statement" => {
            let Some((relative, module)) = parse_from_module(stmt) else {
                return;
            };
            if stmt
                .children()
                .any(|child| child.kind() == "wildcard_import")
            {
                star_imports.push(StarImport { relative, module });
                return;
            }
            for item in stmt.field_children("name") {
                let (orig, bound) = if item.kind() == "aliased_import" {
                    let Some(orig) = item.field("name") else {
                        continue;
                    };
                    let Some(alias) = item.field("alias") else {
                        continue;
                    };
                    (orig.text().into_owned(), alias.text().into_owned())
                } else {
                    let text = item.text().into_owned();
                    (text.clone(), text)
                };
                imports.insert(
                    bound,
                    ImportBinding::Symbol {
                        relative,
                        module: module.clone(),
                        name: orig,
                    },
                );
            }
        }
        _ => {}
    }
}

fn collect_file_scope_block(block: &Node<'_>, scope: &mut FileScope) {
    for child in block.named_children() {
        let unwrapped = definition(child);
        match &*unwrapped.kind() {
            "import_statement" | "import_from_statement" => {
                record_import_stmt(&unwrapped, &mut scope.imports, &mut scope.star_imports);
            }
            "class_definition" => {
                if let Some(name) = unwrapped.field("name") {
                    scope.non_validator_globals.insert(name.text().into_owned());
                }
            }
            "expression_statement" => {
                for expr in unwrapped.named_children() {
                    if expr.kind() == "assignment"
                        && let Some(left) = expr.field("left")
                        && left.kind() == "identifier"
                    {
                        scope.non_validator_globals.insert(left.text().into_owned());
                    }
                }
            }
            "if_statement" => {
                if let Some(consequence) = unwrapped.field("consequence") {
                    collect_file_scope_block(&consequence, scope);
                }
                for clause in unwrapped.named_children() {
                    if matches!(&*clause.kind(), "elif_clause" | "else_clause")
                        && let Some(body) =
                            clause.field("consequence").or_else(|| clause.field("body"))
                    {
                        collect_file_scope_block(&body, scope);
                    }
                }
            }
            "try_statement" | "with_statement" => {
                if let Some(body) = unwrapped.field("body") {
                    collect_file_scope_block(&body, scope);
                }
                for clause in unwrapped.named_children() {
                    if matches!(
                        &*clause.kind(),
                        "except_clause" | "else_clause" | "finally_clause"
                    ) && let Some(body) = clause.named_children().find(|n| n.kind() == "block")
                    {
                        collect_file_scope_block(&body, scope);
                    }
                }
            }
            _ => {}
        }
    }
}

/// The validators of one parsed Python file: its module-level functions and the methods of its
/// module-level classes that check a parameter or pass it on.
pub(crate) fn validators(root: &Node<'_>) -> Vec<Validator> {
    let mut scope = FileScope {
        imports: BTreeMap::new(),
        star_imports: Vec::new(),
        non_validator_globals: BTreeSet::new(),
    };
    collect_file_scope_block(root, &mut scope);
    let mut found = Vec::new();
    for child in root.named_children() {
        let child = definition(child);
        match &*child.kind() {
            "function_definition" => found.extend(validator(&child, None, &scope)),
            "class_definition" => {
                let Some(class) = child.field("name").map(|n| n.text().into_owned()) else {
                    continue;
                };
                let Some(body) = child.field("body") else {
                    continue;
                };
                for member in body.named_children() {
                    let member = definition(member);
                    if member.kind() == "function_definition" {
                        found.extend(validator(&member, Some(&class), &scope));
                    }
                }
            }
            _ => {}
        }
    }
    found
}

fn definition(node: Node<'_>) -> Node<'_> {
    if node.kind() == "decorated_definition"
        && let Some(inner) = node.field("definition")
    {
        return inner;
    }
    node
}

/// The values a function follows, each the parameter it came from.
struct Walk<'s> {
    file: &'s FileScope,
    names: BTreeMap<String, usize>,
    local_bindings: BTreeSet<String>,
    local_imports: BTreeMap<String, ImportBinding>,
    local_star_imports: Vec<StarImport>,
    checked: Vec<Checked>,
}

fn validator(function: &Node<'_>, class: Option<&str>, file: &FileScope) -> Option<Validator> {
    let name = function.field("name")?.text().into_owned();
    let params = parameter_names(function);
    let mut walk = Walk {
        file,
        names: params
            .iter()
            .enumerate()
            .map(|(at, p)| (p.clone(), at))
            .collect(),
        local_bindings: params.iter().cloned().collect(),
        local_imports: BTreeMap::new(),
        local_star_imports: Vec::new(),
        checked: params
            .iter()
            .map(|p| Checked {
                param: p.clone(),
                line: 0,
                guards: BTreeSet::new(),
                calls: Vec::new(),
            })
            .collect(),
    };
    walk.block(&function.field("body")?);
    let checked: Vec<Checked> = walk
        .checked
        .into_iter()
        .filter(|c| !c.guards.is_empty() || !c.calls.is_empty())
        .collect();
    let mut star_imports = file.star_imports.clone();
    star_imports.extend(walk.local_star_imports);
    (!checked.is_empty()).then(|| Validator {
        name: match class {
            Some(class) => format!("{class}.{name}"),
            None => name,
        },
        module_level: class.is_none(),
        params,
        checked,
        star_imports,
    })
}

fn is_conversion(call: &Node<'_>) -> bool {
    let Some(function) = call.field("function") else {
        return false;
    };
    let leaf = match &*function.kind() {
        "identifier" => Some(function.text()),
        "attribute" => function.field("attribute").map(|a| a.text()),
        _ => None,
    };
    leaf.is_some_and(|name| CONVERSIONS.contains(&name.as_ref()))
}

fn dotted_identifier_chain(node: &Node<'_>) -> Option<Vec<String>> {
    match &*node.kind() {
        "identifier" => Some(vec![node.text().into_owned()]),
        "attribute" => {
            let mut parts = dotted_identifier_chain(&node.field("object")?)?;
            parts.push(node.field("attribute")?.text().into_owned());
            Some(parts)
        }
        _ => None,
    }
}

impl Walk<'_> {
    fn line(&mut self, at: usize, node: &Node<'_>) {
        if self.checked[at].line == 0 {
            self.checked[at].line = node.start_pos().line() + 1;
        }
    }

    fn resolve_callee(&self, call: &Node<'_>) -> Option<CalleeTarget> {
        let function = call.field("function")?;
        match &*function.kind() {
            "identifier" => {
                let name = function.text();
                if let Some(binding) = self.local_imports.get(name.as_ref()) {
                    return binding.as_symbol_target();
                }
                if self.local_bindings.contains(name.as_ref()) {
                    return None;
                }
                if let Some(binding) = self.file.imports.get(name.as_ref()) {
                    return binding.as_symbol_target();
                }
                if self.file.non_validator_globals.contains(name.as_ref())
                    || PYTHON_BUILTINS.contains(&name.as_ref())
                {
                    return None;
                }
                Some(CalleeTarget::Bare(name.into_owned()))
            }
            "attribute" => {
                let parts = dotted_identifier_chain(&function)?;
                let (attr, receiver) = parts.split_last()?;
                let (head, tail) = receiver.split_first()?;
                let binding = if let Some(local) = self.local_imports.get(head.as_str()) {
                    local
                } else if self.local_bindings.contains(head.as_str()) {
                    return None;
                } else {
                    self.file.imports.get(head.as_str())?
                };
                let (relative, mut module) = match binding {
                    ImportBinding::Module { relative, module } => (*relative, module.clone()),
                    ImportBinding::Symbol {
                        relative,
                        module,
                        name,
                    } => (*relative, join_dotted(module, name)),
                };
                for segment in tail {
                    module = join_dotted(&module, segment);
                }
                Some(CalleeTarget::Imported {
                    relative,
                    module,
                    name: attr.clone(),
                })
            }
            _ => None,
        }
    }

    /// The followed value a plain name refers to.
    fn value_of(&self, node: &Node<'_>) -> Option<usize> {
        (node.kind() == "identifier")
            .then(|| self.names.get(&*node.text()).copied())
            .flatten()
    }

    /// The followed values a call passes, with how it passes each.
    fn passed(&self, call: &Node<'_>) -> Vec<(usize, Argument)> {
        let Some(arguments) = call.field("arguments") else {
            return Vec::new();
        };
        let mut passed = Vec::new();
        let mut position = 0;
        for argument in arguments.named_children() {
            match &*argument.kind() {
                "keyword_argument" => {
                    if let (Some(name), Some(value)) =
                        (argument.field("name"), argument.field("value"))
                        && let Some(at) = self.value_of(&value)
                    {
                        passed.push((at, Argument::Named(name.text().into_owned())));
                    }
                }
                kind if kind.contains("comment") => {}
                "list_splat" | "dictionary_splat" => return passed,
                _ => {
                    if let Some(at) = self.value_of(&argument) {
                        passed.push((at, Argument::At(position)));
                    }
                    position += 1;
                }
            }
        }
        passed
    }

    /// Records the calls `call` makes with a followed value, returning the value a conversion
    /// or a checking call of it yields.
    fn call(&mut self, call: &Node<'_>) -> Option<usize> {
        let passed = self.passed(call);
        let (&(first, _), _) = passed.split_first()?;
        if is_conversion(call) {
            return passed
                .iter()
                .find(|(_, a)| *a == Argument::At(0))
                .map(|(at, _)| *at);
        }
        if let Some(target) = self.resolve_callee(call) {
            for (at, argument) in passed {
                self.line(at, call);
                self.checked[at].calls.push((target.clone(), argument));
            }
        }
        Some(first)
    }

    fn block(&mut self, block: &Node<'_>) {
        for statement in block.named_children() {
            self.statement(&statement);
        }
    }

    fn statement(&mut self, statement: &Node<'_>) {
        match &*statement.kind() {
            "import_statement" | "import_from_statement" => {
                record_import_stmt(
                    statement,
                    &mut self.local_imports,
                    &mut self.local_star_imports,
                );
            }
            "function_definition" | "class_definition" | "decorated_definition" => {
                let inner = definition(statement.clone());
                if let Some(name) = inner.field("name") {
                    let bound = name.text().into_owned();
                    self.local_imports.remove(&bound);
                    self.local_bindings.insert(bound);
                }
            }
            "expression_statement" => {
                for expression in statement.named_children() {
                    self.expression(&expression);
                }
            }
            "return_statement" => {
                if let Some(value) = statement.named_children().next()
                    && value.kind() == "call"
                {
                    self.call(&value);
                }
            }
            "if_statement" => {
                self.guard(statement);
                for clause in statement.named_children() {
                    if clause.kind() == "elif_clause" {
                        self.guard(&clause);
                    }
                }
            }
            "try_statement" | "with_statement" => {
                if let Some(body) = statement.field("body") {
                    self.block(&body);
                }
            }
            _ => {}
        }
    }

    fn expression(&mut self, expression: &Node<'_>) {
        match &*expression.kind() {
            "assignment" => {
                let (Some(left), Some(right)) =
                    (expression.field("left"), expression.field("right"))
                else {
                    return;
                };
                let value = match &*right.kind() {
                    "call" => self.call(&right),
                    "identifier" => self.value_of(&right),
                    _ => None,
                };
                if left.kind() == "identifier" {
                    let name = left.text().into_owned();
                    self.local_imports.remove(&name);
                    self.local_bindings.insert(name.clone());
                    match value {
                        Some(at) => {
                            self.line(at, &left);
                            self.names.insert(name, at);
                        }
                        None => {
                            self.names.remove(&name);
                        }
                    }
                }
            }
            "call" => {
                self.call(expression);
            }
            _ => {}
        }
    }

    /// Adds the guards of an `if` or `elif` whose block ends in `raise`.
    fn guard(&mut self, clause: &Node<'_>) {
        let (Some(condition), Some(consequence)) =
            (clause.field("condition"), clause.field("consequence"))
        else {
            return;
        };
        if consequence
            .named_children()
            .filter(|s| !s.kind().contains("comment"))
            .last()
            .is_none_or(|s| s.kind() != "raise_statement")
        {
            return;
        }
        for at in 0..self.checked.len() {
            let holes: Vec<String> = self
                .names
                .iter()
                .filter(|&(_, &v)| v == at)
                .map(|(n, _)| n.clone())
                .collect();
            let test = form(&condition, &holes, false);
            let operands = match test {
                Form::Chain(Connective::Or, parts) => parts,
                other => vec![other],
            };
            for operand in operands {
                let operand = canonical_form(operand);
                if !form_reads_hole(&operand) {
                    continue;
                }
                let mut key = String::new();
                form_key(&operand, &mut key);
                self.line(at, &condition);
                self.checked[at].guards.insert(key);
            }
        }
    }
}

/// Every hole as `?0`, and `np.all(E)`/`np.any(E)` as `E.all()`/`E.any()`.
fn canonical_tree(tree: Tree) -> Tree {
    match tree {
        Tree::Hole(_) => Tree::Hole(0),
        Tree::Leaf(text) => Tree::Leaf(text),
        Tree::Node {
            kind,
            text,
            children,
        } => {
            let children: Vec<Tree> = children.into_iter().map(canonical_tree).collect();
            if kind == "call"
                && let [
                    Tree::Node {
                        kind: callee_kind,
                        children: callee,
                        ..
                    },
                    Tree::Node {
                        kind: args_kind,
                        children: args,
                        text: args_text,
                    },
                ] = children.as_slice()
                && callee_kind == "attribute"
                && args_kind == "argument_list"
                && let [Tree::Leaf(module), Tree::Leaf(dot), Tree::Leaf(method)] = callee.as_slice()
                && matches!(module.as_str(), "np" | "numpy")
                && matches!(method.as_str(), "all" | "any")
                && let [open, inner, close] = args.as_slice()
            {
                return Tree::Node {
                    kind,
                    text,
                    children: vec![
                        Tree::Node {
                            kind: callee_kind.clone(),
                            text: String::new(),
                            children: vec![
                                inner.clone(),
                                Tree::Leaf(dot.clone()),
                                Tree::Leaf(method.clone()),
                            ],
                        },
                        Tree::Node {
                            kind: args_kind.clone(),
                            text: args_text.clone(),
                            children: vec![open.clone(), close.clone()],
                        },
                    ],
                };
            }
            Tree::Node {
                kind,
                text,
                children,
            }
        }
    }
}

/// `X == 0` as `not X` and `X != 0` as `X`, then [`canonical_tree`] on every atom.
fn canonical_form(form: Form) -> Form {
    match form {
        Form::Chain(c, parts) => Form::Chain(c, parts.into_iter().map(canonical_form).collect()),
        Form::Not(t) => Form::Not(canonical_tree(t)),
        Form::Atom(t) => {
            if let Tree::Node { kind, children, .. } = &t
                && kind == "comparison_operator"
                && let [left, Tree::Leaf(op), Tree::Leaf(zero)] = children.as_slice()
                && zero == "0"
            {
                match op.as_str() {
                    "==" => return Form::Not(canonical_tree(left.clone())),
                    "!=" => return Form::Atom(canonical_tree(left.clone())),
                    _ => {}
                }
            }
            Form::Atom(canonical_tree(t))
        }
    }
}

/// A validator with the module that defines it.
struct Entry<'v> {
    module: Option<&'v str>,
    is_init: bool,
    validator: &'v Validator,
}

/// The guards one value of one validator meets, following its calls, and the module-level
/// functions those calls reach.
struct Signature<'v> {
    guards: BTreeSet<String>,
    reaches: BTreeSet<(Option<&'v str>, &'v str)>,
}

struct Resolver<'v> {
    by_name: BTreeMap<&'v str, Vec<Entry<'v>>>,
}

fn is_init_path(path: &str) -> bool {
    std::path::Path::new(path)
        .file_name()
        .is_some_and(|name| name == "__init__.py")
}

fn resolve_module_spec(
    caller_module: Option<&str>,
    caller_is_init: bool,
    relative: usize,
    module: &str,
) -> Option<String> {
    if relative == 0 {
        return (!module.is_empty()).then(|| module.to_owned());
    }
    let caller = caller_module?;
    let mut parts: Vec<&str> = caller.split('.').collect();
    let pop_count = if caller_is_init {
        relative.saturating_sub(1)
    } else {
        relative
    };
    if pop_count > parts.len() {
        return None;
    }
    parts.truncate(parts.len() - pop_count);
    let base = parts.join(".");
    let joined = join_dotted(&base, module);
    (!joined.is_empty()).then_some(joined)
}

fn match_module_entries<'a, 'v>(
    entries: &'a [Entry<'v>],
    target_module: &str,
) -> Option<&'a Entry<'v>> {
    if let Some(exact) = entries.iter().find(|e| e.module == Some(target_module)) {
        return Some(exact);
    }
    let prefix = format!("{target_module}.");
    let mut matches = entries
        .iter()
        .filter(|e| e.module.is_some_and(|m| m.starts_with(&prefix)));
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

impl<'v> Resolver<'v> {
    fn callee(
        &self,
        target: &CalleeTarget,
        module: Option<&str>,
        is_init: bool,
        star_imports: &[StarImport],
    ) -> Option<&Entry<'v>> {
        match target {
            CalleeTarget::Imported {
                relative,
                module: target_mod,
                name,
            } => {
                let resolved = resolve_module_spec(module, is_init, *relative, target_mod)?;
                let entries = self.by_name.get(name.as_str())?;
                match_module_entries(entries, &resolved)
            }
            CalleeTarget::Bare(name) => {
                let entries = self.by_name.get(name.as_str())?;
                if let Some(local) = entries.iter().find(|e| e.module == module) {
                    return Some(local);
                }
                if !star_imports.is_empty() {
                    for star in star_imports {
                        if let Some(resolved) =
                            resolve_module_spec(module, is_init, star.relative, &star.module)
                            && let Some(found) = match_module_entries(entries, &resolved)
                        {
                            return Some(found);
                        }
                    }
                    return None;
                }
                if entries.len() == 1 {
                    entries.first()
                } else {
                    None
                }
            }
        }
    }

    /// Whether one callee of the value already meets every guard in `guards`, so the copy is
    /// that callee, not this function.
    fn callee_covers(
        &self,
        module: Option<&str>,
        is_init: bool,
        star_imports: &[StarImport],
        checked: &Checked,
        guards: &BTreeSet<String>,
    ) -> bool {
        let only_calls = Checked {
            guards: BTreeSet::new(),
            ..checked.clone()
        };
        checked.calls.iter().any(|call| {
            let one = Checked {
                calls: vec![call.clone()],
                ..only_calls.clone()
            };
            guards.is_subset(
                &self
                    .signature(module, is_init, star_imports, &one, CALL_DEPTH)
                    .guards,
            )
        })
    }

    fn signature(
        &self,
        module: Option<&str>,
        is_init: bool,
        star_imports: &[StarImport],
        checked: &Checked,
        depth: usize,
    ) -> Signature<'v> {
        let mut signature = Signature {
            guards: checked.guards.clone(),
            reaches: BTreeSet::new(),
        };
        if depth == 0 {
            return signature;
        }
        for (target, argument) in &checked.calls {
            let Some(entry) = self.callee(target, module, is_init, star_imports) else {
                continue;
            };
            signature
                .reaches
                .insert((entry.module, entry.validator.name.as_str()));
            let Some(target_param) = entry.validator.checked.iter().find(|c| match argument {
                Argument::Named(param) => c.param == *param,
                Argument::At(at) => entry.validator.params.get(*at) == Some(&c.param),
            }) else {
                continue;
            };
            let inner = self.signature(
                entry.module,
                entry.is_init,
                &entry.validator.star_imports,
                target_param,
                depth - 1,
            );
            signature.guards.extend(inner.guards);
            signature.reaches.extend(inner.reaches);
        }
        signature
    }
}

/// Reports the functions of `files` that repeat a `preferred` helper's guards. Each input is a
/// file's shown path, its dotted module name, and its validators.
pub(crate) fn validator_copies(
    files: &[(&str, Option<&str>, &[Validator])],
    preferred: &[String],
) -> Vec<ValidatorCopy> {
    if preferred.is_empty() {
        return Vec::new();
    }
    let mut resolver = Resolver {
        by_name: BTreeMap::new(),
    };
    for &(path, module, validators) in files {
        let is_init = is_init_path(path);
        for validator in validators.iter().filter(|v| v.module_level) {
            resolver
                .by_name
                .entry(validator.name.as_str())
                .or_default()
                .push(Entry {
                    module,
                    is_init,
                    validator,
                });
        }
    }
    let mut helpers = Vec::new();
    for dotted in preferred {
        let Some((module, name)) = dotted.rsplit_once('.') else {
            continue;
        };
        let Some(entry) = resolver
            .by_name
            .get(name)
            .and_then(|entries| entries.iter().find(|e| e.module == Some(module)))
        else {
            continue;
        };
        let Some(first) = entry.validator.checked.first() else {
            continue;
        };
        let signature = resolver.signature(
            entry.module,
            entry.is_init,
            &entry.validator.star_imports,
            first,
            CALL_DEPTH,
        );
        if signature.guards.len() >= HELPER_GUARDS {
            helpers.push((module, name, signature));
        }
    }
    let mut copies = Vec::new();
    for &(path, module, validators) in files {
        let is_init = is_init_path(path);
        for validator in validators {
            let is_preferred = validator.module_level
                && module.is_some_and(|m| {
                    preferred
                        .iter()
                        .any(|p| p.rsplit_once('.') == Some((m, &validator.name)))
                });
            for checked in &validator.checked {
                let signature = resolver.signature(
                    module,
                    is_init,
                    &validator.star_imports,
                    checked,
                    CALL_DEPTH,
                );
                let best = helpers
                    .iter()
                    .filter(|(helper_module, name, helper)| {
                        let helper_calls_it = validator.module_level
                            && helper.reaches.contains(&(module, validator.name.as_str()));
                        !is_preferred
                            && !helper_calls_it
                            && !signature.reaches.contains(&(Some(*helper_module), *name))
                            && helper.guards.is_subset(&signature.guards)
                            && !resolver.callee_covers(
                                module,
                                is_init,
                                &validator.star_imports,
                                checked,
                                &helper.guards,
                            )
                    })
                    .max_by_key(|(_, _, helper)| helper.guards.len());
                let Some((helper_module, name, helper)) = best else {
                    continue;
                };
                copies.push(ValidatorCopy {
                    path: path.to_owned(),
                    line: checked.line,
                    helper: (*name).to_owned(),
                    message: format!(
                        "`{}` checks `{}` with the {} guards of `{name}` from `{helper_module}`. Call `{name}({}, ...)` instead.",
                        validator.name,
                        checked.param,
                        helper.guards.len(),
                        checked.param,
                    ),
                });
            }
        }
    }
    copies.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
    copies
}
