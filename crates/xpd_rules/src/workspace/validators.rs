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
use xpd_python::{PyNode, SynField, SynKind};

/// The fewest guards a preferred helper needs before the rule matches it.
const HELPER_GUARDS: usize = 2;
/// How many call levels a signature follows.
const CALL_DEPTH: usize = 4;
/// Calls that convert an array-like without checking it.
const CONVERSIONS: &[&str] = &["asarray", "array", "asanyarray", "ascontiguousarray"];

/// How a call passes the checked value: by position or by keyword.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Argument {
    At(usize),
    Named(String),
}

/// A call target that may resolve to a project validator function.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CalleeTarget {
    Bare(String),
    Imported {
        relative: usize,
        module: String,
        name: String,
    },
}

/// A `from <module> import *` directive in scope for a validator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StarImport {
    relative: usize,
    module: String,
}

/// What one function checks about one parameter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checked {
    param: String,
    line: usize,
    guards: BTreeSet<String>,
    calls: Vec<(CalleeTarget, Argument)>,
}

/// The checks of one function or method.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Validator {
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
pub struct ValidatorCopy {
    pub path: String,
    pub line: usize,
    pub helper: String,
    pub message: String,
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

fn parse_from_module(stmt: PyNode<'_>) -> Option<(usize, String)> {
    let module = stmt.field(SynField::ModuleName)?;
    if module.kind() != SynKind::RelativeImport {
        return Some((0, module.text().to_owned()));
    }
    let dots = module.child(0).map_or(1, |prefix| prefix.text().len());
    let named = module
        .children()
        .find(|child| child.kind() == SynKind::DottedName)
        .map_or_else(String::new, |node| node.text().to_owned());
    Some((dots, named))
}

fn record_import_stmt(
    stmt: PyNode<'_>,
    imports: &mut BTreeMap<String, ImportBinding>,
    star_imports: &mut Vec<StarImport>,
) {
    match stmt.kind() {
        SynKind::ImportStatement => {
            for item in stmt.field_children(SynField::Name) {
                if item.kind() == SynKind::AliasedImport {
                    if let (Some(orig), Some(alias)) =
                        (item.field(SynField::Name), item.field(SynField::Alias))
                    {
                        imports.insert(
                            alias.text().to_owned(),
                            ImportBinding::Module {
                                relative: 0,
                                module: orig.text().to_owned(),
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
        SynKind::ImportFromStatement => {
            let Some((relative, module)) = parse_from_module(stmt) else {
                return;
            };
            if stmt
                .children()
                .any(|child| child.kind() == SynKind::WildcardImport)
            {
                star_imports.push(StarImport { relative, module });
                return;
            }
            for item in stmt.field_children(SynField::Name) {
                let (orig, bound) = if item.kind() == SynKind::AliasedImport {
                    let Some(orig) = item.field(SynField::Name) else {
                        continue;
                    };
                    let Some(alias) = item.field(SynField::Alias) else {
                        continue;
                    };
                    (orig.text().to_owned(), alias.text().to_owned())
                } else {
                    let text = item.text().to_owned();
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

fn collect_file_scope_block(block: PyNode<'_>, scope: &mut FileScope) {
    for child in block.named_children() {
        let unwrapped = definition(child);
        match unwrapped.kind() {
            SynKind::ImportStatement | SynKind::ImportFromStatement => {
                record_import_stmt(unwrapped, &mut scope.imports, &mut scope.star_imports);
            }
            SynKind::ClassDefinition => {
                if let Some(name) = unwrapped.field(SynField::Name) {
                    scope.non_validator_globals.insert(name.text().to_owned());
                }
            }
            SynKind::ExpressionStatement => {
                for expr in unwrapped.named_children() {
                    if expr.kind() == SynKind::Assignment
                        && let Some(left) = expr.field(SynField::Left)
                        && left.kind() == SynKind::Identifier
                    {
                        scope.non_validator_globals.insert(left.text().to_owned());
                    }
                }
            }
            SynKind::IfStatement => {
                if let Some(consequence) = unwrapped.field(SynField::Consequence) {
                    collect_file_scope_block(consequence, scope);
                }
                for clause in unwrapped.named_children() {
                    if matches!(clause.kind(), SynKind::ElifClause | SynKind::ElseClause)
                        && let Some(body) = clause
                            .field(SynField::Consequence)
                            .or_else(|| clause.field(SynField::Body))
                    {
                        collect_file_scope_block(body, scope);
                    }
                }
            }
            SynKind::TryStatement | SynKind::WithStatement => {
                if let Some(body) = unwrapped.field(SynField::Body) {
                    collect_file_scope_block(body, scope);
                }
                for clause in unwrapped.named_children() {
                    if matches!(
                        clause.kind(),
                        SynKind::ExceptClause | SynKind::ElseClause | SynKind::FinallyClause
                    ) && let Some(body) =
                        clause.named_children().find(|n| n.kind() == SynKind::Block)
                    {
                        collect_file_scope_block(body, scope);
                    }
                }
            }
            _ => {}
        }
    }
}

/// The validators of one parsed Python file: its module-level functions and the methods of its
/// module-level classes that check a parameter or pass it on.
pub fn extract_validators(root: PyNode<'_>) -> Vec<Validator> {
    let mut scope = FileScope {
        imports: BTreeMap::new(),
        star_imports: Vec::new(),
        non_validator_globals: BTreeSet::new(),
    };
    collect_file_scope_block(root, &mut scope);
    let mut found = Vec::new();
    for child in root.named_children() {
        let child = definition(child);
        match child.kind() {
            SynKind::FunctionDefinition => found.extend(validator(child, None, &scope)),
            SynKind::ClassDefinition => {
                let Some(class) = child.field(SynField::Name).map(|n| n.text().to_owned()) else {
                    continue;
                };
                let Some(body) = child.field(SynField::Body) else {
                    continue;
                };
                for member in body.named_children() {
                    let member = definition(member);
                    if member.kind() == SynKind::FunctionDefinition {
                        found.extend(validator(member, Some(&class), &scope));
                    }
                }
            }
            _ => {}
        }
    }
    found
}

fn definition(node: PyNode<'_>) -> PyNode<'_> {
    if node.kind() == SynKind::DecoratedDefinition
        && let Some(inner) = node.field(SynField::Definition)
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

fn validator(function: PyNode<'_>, class: Option<&str>, file: &FileScope) -> Option<Validator> {
    let name = function.field(SynField::Name)?.text().to_owned();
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
    walk.block(function.field(SynField::Body)?);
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

fn is_conversion(call: PyNode<'_>) -> bool {
    let Some(function) = call.field(SynField::Function) else {
        return false;
    };
    let leaf = match function.kind() {
        SynKind::Identifier => Some(function.text()),
        SynKind::Attribute => function.field(SynField::Attribute).map(PyNode::text),
        _ => None,
    };
    leaf.is_some_and(|name| CONVERSIONS.contains(&name))
}

fn dotted_identifier_chain(node: PyNode<'_>) -> Option<Vec<String>> {
    match node.kind() {
        SynKind::Identifier => Some(vec![node.text().to_owned()]),
        SynKind::Attribute => {
            let mut parts = dotted_identifier_chain(node.field(SynField::Object)?)?;
            parts.push(node.field(SynField::Attribute)?.text().to_owned());
            Some(parts)
        }
        _ => None,
    }
}

impl Walk<'_> {
    fn line(&mut self, at: usize, node: PyNode<'_>) {
        if self.checked[at].line == 0 {
            self.checked[at].line = node.line();
        }
    }

    fn resolve_callee(&self, call: PyNode<'_>) -> Option<CalleeTarget> {
        let function = call.field(SynField::Function)?;
        match function.kind() {
            SynKind::Identifier => {
                let name = function.text();
                if let Some(binding) = self.local_imports.get(name) {
                    return binding.as_symbol_target();
                }
                if self.local_bindings.contains(name) {
                    return None;
                }
                if let Some(binding) = self.file.imports.get(name) {
                    return binding.as_symbol_target();
                }
                if self.file.non_validator_globals.contains(name) || xpd_facts::is_builtin(name) {
                    return None;
                }
                Some(CalleeTarget::Bare(name.to_owned()))
            }
            SynKind::Attribute => {
                let parts = dotted_identifier_chain(function)?;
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
    fn value_of(&self, node: PyNode<'_>) -> Option<usize> {
        (node.kind() == SynKind::Identifier)
            .then(|| self.names.get(node.text()).copied())
            .flatten()
    }

    /// The followed values a call passes, with how it passes each.
    fn passed(&self, call: PyNode<'_>) -> Vec<(usize, Argument)> {
        let Some(arguments) = call.field(SynField::Arguments) else {
            return Vec::new();
        };
        let mut passed = Vec::new();
        let mut position = 0;
        for argument in arguments.named_children() {
            match argument.kind() {
                SynKind::KeywordArgument => {
                    if let (Some(name), Some(value)) = (
                        argument.field(SynField::Name),
                        argument.field(SynField::Value),
                    ) && let Some(at) = self.value_of(value)
                    {
                        passed.push((at, Argument::Named(name.text().to_owned())));
                    }
                }
                SynKind::Comment => {}
                SynKind::ListSplat | SynKind::DictionarySplat => return passed,
                _ => {
                    if let Some(at) = self.value_of(argument) {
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
    fn call(&mut self, call: PyNode<'_>) -> Option<usize> {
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

    fn block(&mut self, block: PyNode<'_>) {
        for statement in block.named_children() {
            self.statement(statement);
        }
    }

    fn statement(&mut self, statement: PyNode<'_>) {
        match statement.kind() {
            SynKind::ImportStatement | SynKind::ImportFromStatement => {
                record_import_stmt(
                    statement,
                    &mut self.local_imports,
                    &mut self.local_star_imports,
                );
            }
            SynKind::FunctionDefinition
            | SynKind::ClassDefinition
            | SynKind::DecoratedDefinition => {
                let inner = definition(statement);
                if let Some(name) = inner.field(SynField::Name) {
                    let bound = name.text().to_owned();
                    self.local_imports.remove(&bound);
                    self.local_bindings.insert(bound);
                }
            }
            SynKind::ExpressionStatement => {
                for expression in statement.named_children() {
                    self.expression(expression);
                }
            }
            SynKind::ReturnStatement => {
                if let Some(value) = statement.named_children().next()
                    && value.kind() == SynKind::Call
                {
                    self.call(value);
                }
            }
            SynKind::IfStatement => {
                self.guard(statement);
                for clause in statement.named_children() {
                    if clause.kind() == SynKind::ElifClause {
                        self.guard(clause);
                    }
                }
            }
            SynKind::TryStatement | SynKind::WithStatement => {
                if let Some(body) = statement.field(SynField::Body) {
                    self.block(body);
                }
            }
            _ => {}
        }
    }

    fn expression(&mut self, expression: PyNode<'_>) {
        match expression.kind() {
            SynKind::Assignment => {
                let (Some(left), Some(right)) = (
                    expression.field(SynField::Left),
                    expression.field(SynField::Right),
                ) else {
                    return;
                };
                let value = match right.kind() {
                    SynKind::Call => self.call(right),
                    SynKind::Identifier => self.value_of(right),
                    _ => None,
                };
                if left.kind() == SynKind::Identifier {
                    let name = left.text().to_owned();
                    self.local_imports.remove(&name);
                    self.local_bindings.insert(name.clone());
                    match value {
                        Some(at) => {
                            self.line(at, left);
                            self.names.insert(name, at);
                        }
                        None => {
                            self.names.remove(&name);
                        }
                    }
                }
            }
            SynKind::Call => {
                self.call(expression);
            }
            _ => {}
        }
    }

    /// Adds the guards of an `if` or `elif` whose block ends in `raise`.
    fn guard(&mut self, clause: PyNode<'_>) {
        let (Some(condition), Some(consequence)) = (
            clause.field(SynField::Condition),
            clause.field(SynField::Consequence),
        ) else {
            return;
        };
        if consequence
            .named_children()
            .filter(|s| s.kind() != SynKind::Comment)
            .last()
            .is_none_or(|s| s.kind() != SynKind::RaiseStatement)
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
            let test = form(condition, &holes, false);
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
                self.line(at, condition);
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
pub fn validator_copies(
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::tests::on;

    const VALIDATORS: &str = "import numpy as np\n\n\ndef finite_real_array(values, message):\n    raw = np.asarray(values)\n    if raw.dtype.kind not in \"iuf\" or not np.isfinite(raw).all():\n        raise ValueError(message)\n    return np.asarray(raw, dtype=np.float64)\n\n\ndef nonempty_finite_real_array(values, label):\n    \"\"\"Doc.\"\"\"\n    message = f\"{label} must be nonempty\"\n    array = finite_real_array(values, message)\n    if not array.size:\n        raise ValueError(message)\n    return array\n";

    /// One row: a label, the code of a second module, and a text of its finding, or `None` when it
    /// stays quiet.
    type Row = (&'static str, &'static str, Option<&'static str>);

    /// A function repeats a `preferred-helpers` validator when the raise guards it applies to one
    /// parameter, following conversions and calls, include every guard of the helper (dynd/xpd#121).
    /// A missing guard, guards split over two parameters, a test that returns instead of raising, a
    /// function that already calls the helper, and the callers of a reported copy stay quiet.
    const VALIDATOR_ROWS: &[Row] = &[
        (
            "inline copy after asarray",
            "def risk_array(values):\n    array = np.asarray(values)\n    if array.dtype.kind not in \"iuf\":\n        raise ValueError\n    if not array.size or not np.isfinite(array).all():\n        msg = \"bad\"\n        raise ValueError(msg)\n    return array\n",
            Some("`nonempty_finite_real_array(values, ...)`"),
        ),
        (
            "helper's callee plus the missing guard",
            "def impact(data, ndim):\n    array = finite_real_array(data, \"bad\")\n    if array.ndim != ndim or array.size == 0:\n        raise ValueError\n    return array\n",
            Some("`nonempty_finite_real_array(data, ...)`"),
        ),
        (
            "np.all and a size comparison",
            "def check(x):\n    try:\n        a = np.asarray(x)\n    except TypeError as e:\n        raise ValueError from e\n    if a.size == 0 or a.dtype.kind not in \"iuf\" or not np.all(np.isfinite(a)):\n        raise ValueError\n",
            Some("`nonempty_finite_real_array(x, ...)`"),
        ),
        (
            "method",
            "class Model:\n    def fit(self, y):\n        y = np.asarray(y)\n        if not y.size or y.dtype.kind not in \"iuf\" or not np.isfinite(y).all():\n            raise ValueError\n        return self\n",
            Some("`Model.fit` checks `y`"),
        ),
        (
            "missing the size guard",
            "def check(x):\n    a = np.asarray(x)\n    if a.dtype.kind not in \"iuf\" or not np.isfinite(a).all():\n        raise ValueError\n",
            None,
        ),
        (
            "guards split over two parameters",
            "def check(x, y):\n    a = np.asarray(x)\n    b = np.asarray(y)\n    if a.dtype.kind not in \"iuf\" or not b.size or not np.isfinite(a).all():\n        raise ValueError\n",
            None,
        ),
        (
            "test returns instead of raising",
            "def check(x):\n    a = np.asarray(x)\n    if not a.size or a.dtype.kind not in \"iuf\" or not np.isfinite(a).all():\n        return None\n    return a\n",
            None,
        ),
        (
            "already calls the helper",
            "def check(x):\n    a = nonempty_finite_real_array(x, \"x\")\n    if a.ndim != 1:\n        raise ValueError\n    return a\n",
            None,
        ),
        (
            "caller of a reported copy",
            "def local_copy(v):\n    a = np.asarray(v)\n    if not a.size or a.dtype.kind not in \"iuf\" or not np.isfinite(a).all():\n        raise ValueError\n    return a\n\n\ndef caller(prices):\n    p = local_copy(prices)\n    if p.ndim != 1:\n        raise ValueError\n    return p\n",
            Some("`local_copy` checks `v`"),
        ),
    ];

    #[test]
    fn preferred_helper_boundary_table() {
        let helpers = on(VALIDATORS, extract_validators);
        let preferred = ["pkg._arrays.nonempty_finite_real_array".to_owned()];
        for &(label, code, expected) in VALIDATOR_ROWS {
            let site = on(code, extract_validators);
            let files = [
                ("pkg/_arrays.py", Some("pkg._arrays"), helpers.as_slice()),
                ("pkg/user.py", Some("pkg.user"), site.as_slice()),
            ];
            let copies = validator_copies(&files, &preferred);
            let messages: Vec<&str> = copies.iter().map(|c| c.message.as_str()).collect();
            assert!(
                copies.iter().all(|c| c.path == "pkg/user.py"),
                "{label}: the helper module reports itself: {messages:?}"
            );
            match expected {
                Some(text) => assert!(
                    messages.len() == 1 && messages[0].contains(text),
                    "{label}: {messages:?}"
                ),
                None => assert!(messages.is_empty(), "{label}: {messages:?}"),
            }
            let unlisted = validator_copies(&files, &[]);
            assert!(
                unlisted.is_empty(),
                "{label}: reports without preferred-helpers"
            );
        }
    }

    #[test]
    fn preferred_helper_ignores_external_and_method_callees() {
        let helpers = on(VALIDATORS, extract_validators);
        let unrelated_module = on(
            "import numpy as np\n\n\ndef validate(values):\n    raw = np.asarray(values)\n    if raw.dtype.kind not in \"iuf\" or not np.isfinite(raw).all():\n        raise ValueError\n    return raw\n",
            extract_validators,
        );
        let preferred = ["pkg._arrays.nonempty_finite_real_array".to_owned()];

        let cases: &[(&str, &str, Option<&str>)] = &[
            (
                "external module attribute call does not borrow project validate",
                "import ext\n\n\ndef check(x):\n    a = ext.validate(x)\n    if not a.size:\n        raise ValueError\n    return a\n",
                None,
            ),
            (
                "external from-import does not borrow project validate",
                "from ext import validate\n\n\ndef check(x):\n    a = validate(x)\n    if not a.size:\n        raise ValueError\n    return a\n",
                None,
            ),
            (
                "method call self.validate does not borrow project validate",
                "class Runner:\n    def check(self, x):\n        a = self.validate(x)\n        if not a.size:\n            raise ValueError\n        return a\n",
                None,
            ),
            (
                "object method call obj.validate does not borrow project validate",
                "def check(obj, x):\n    a = obj.validate(x)\n    if not a.size:\n        raise ValueError\n    return a\n",
                None,
            ),
            (
                "external star import does not borrow project validate",
                "from ext import *\n\n\ndef check(x):\n    a = validate(x)\n    if not a.size:\n        raise ValueError\n    return a\n",
                None,
            ),
            (
                "parameter shadowing does not borrow project validate",
                "def check(x, validate):\n    a = validate(x)\n    if not a.size:\n        raise ValueError\n    return a\n",
                None,
            ),
            (
                "explicitly imported project helper resolves across modules",
                "from pkg._arrays import finite_real_array as fra\n\n\ndef impact(data):\n    array = fra(data, \"bad\")\n    if array.size == 0:\n        raise ValueError\n    return array\n",
                Some("`nonempty_finite_real_array(data, ...)`"),
            ),
            (
                "qualified imported project module resolves across modules",
                "from pkg import _arrays as arr\n\n\ndef impact(data):\n    array = arr.finite_real_array(data, \"bad\")\n    if array.size == 0:\n        raise ValueError\n    return array\n",
                Some("`nonempty_finite_real_array(data, ...)`"),
            ),
            (
                "relative import resolves across modules",
                "from ._arrays import finite_real_array\n\n\ndef impact(data):\n    array = finite_real_array(data, \"bad\")\n    if array.size == 0:\n        raise ValueError\n    return array\n",
                Some("`nonempty_finite_real_array(data, ...)`"),
            ),
        ];

        for &(label, code, expected) in cases {
            let site = on(code, extract_validators);
            let files = [
                ("pkg/_arrays.py", Some("pkg._arrays"), helpers.as_slice()),
                (
                    "pkg/other.py",
                    Some("pkg.other"),
                    unrelated_module.as_slice(),
                ),
                ("pkg/user.py", Some("pkg.user"), site.as_slice()),
            ];
            let copies = validator_copies(&files, &preferred);
            let messages: Vec<&str> = copies.iter().map(|c| c.message.as_str()).collect();
            match expected {
                Some(text) => assert!(
                    messages.len() == 1 && messages[0].contains(text),
                    "{label}: {messages:?}"
                ),
                None => assert!(messages.is_empty(), "{label}: {messages:?}"),
            }
        }
    }
}
