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

/// How a call passes the checked value: by position or by keyword.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Argument {
    At(usize),
    Named(String),
}

/// What one function checks about one parameter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Checked {
    param: String,
    line: usize,
    guards: BTreeSet<String>,
    calls: Vec<(String, Argument)>,
}

/// The checks of one function or method.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Validator {
    /// The bare name of a module-level function, or `Class.method`.
    name: String,
    module_level: bool,
    params: Vec<String>,
    checked: Vec<Checked>,
}

/// One function that repeats a preferred helper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidatorCopy {
    pub(crate) path: String,
    pub(crate) line: usize,
    pub(crate) helper: String,
    pub(crate) message: String,
}

/// The validators of one parsed Python file: its module-level functions and the methods of its
/// module-level classes that check a parameter or pass it on.
pub(crate) fn validators(root: &Node<'_>) -> Vec<Validator> {
    let mut found = Vec::new();
    for child in root.named_children() {
        let child = definition(child);
        match &*child.kind() {
            "function_definition" => found.extend(validator(&child, None)),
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
                        found.extend(validator(&member, Some(&class)));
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
struct Walk {
    names: BTreeMap<String, usize>,
    checked: Vec<Checked>,
}

fn validator(function: &Node<'_>, class: Option<&str>) -> Option<Validator> {
    let name = function.field("name")?.text().into_owned();
    let params = parameter_names(function);
    let mut walk = Walk {
        names: params
            .iter()
            .enumerate()
            .map(|(at, p)| (p.clone(), at))
            .collect(),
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
    (!checked.is_empty()).then(|| Validator {
        name: match class {
            Some(class) => format!("{class}.{name}"),
            None => name,
        },
        module_level: class.is_none(),
        params,
        checked,
    })
}

/// The last dotted segment of a callee, such as `asarray` for `np.asarray`.
fn callee_name(call: &Node<'_>) -> Option<String> {
    let function = call.field("function")?;
    match &*function.kind() {
        "identifier" => Some(function.text().into_owned()),
        "attribute" => function.field("attribute").map(|a| a.text().into_owned()),
        _ => None,
    }
}

impl Walk {
    fn line(&mut self, at: usize, node: &Node<'_>) {
        if self.checked[at].line == 0 {
            self.checked[at].line = node.start_pos().line() + 1;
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
        let name = callee_name(call)?;
        let passed = self.passed(call);
        let (&(first, _), _) = passed.split_first()?;
        if CONVERSIONS.contains(&name.as_str()) {
            return passed
                .iter()
                .find(|(_, a)| *a == Argument::At(0))
                .map(|(at, _)| *at);
        }
        for (at, argument) in passed {
            self.line(at, call);
            self.checked[at].calls.push((name.clone(), argument));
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
    validator: &'v Validator,
}

/// The guards one value of one validator meets, following its calls, and the module-level
/// functions those calls reach.
struct Signature {
    guards: BTreeSet<String>,
    reaches: BTreeSet<String>,
}

struct Resolver<'v> {
    by_name: BTreeMap<&'v str, Vec<Entry<'v>>>,
}

impl<'v> Resolver<'v> {
    fn callee(&self, name: &str, module: Option<&str>) -> Option<&Entry<'v>> {
        let entries = self.by_name.get(name)?;
        entries
            .iter()
            .find(|e| e.module == module)
            .or_else(|| entries.first())
    }

    /// Whether one callee of the value already meets every guard in `guards`, so the copy is
    /// that callee, not this function.
    fn callee_covers(
        &self,
        module: Option<&str>,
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
            guards.is_subset(&self.signature(module, &one, CALL_DEPTH).guards)
        })
    }

    fn signature(&self, module: Option<&str>, checked: &Checked, depth: usize) -> Signature {
        let mut signature = Signature {
            guards: checked.guards.clone(),
            reaches: BTreeSet::new(),
        };
        if depth == 0 {
            return signature;
        }
        for (name, argument) in &checked.calls {
            let Some(entry) = self.callee(name, module) else {
                continue;
            };
            signature.reaches.insert(name.clone());
            let Some(target) = entry.validator.checked.iter().find(|c| match argument {
                Argument::Named(param) => c.param == *param,
                Argument::At(at) => entry.validator.params.get(*at) == Some(&c.param),
            }) else {
                continue;
            };
            let inner = self.signature(entry.module, target, depth - 1);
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
    for &(_, module, validators) in files {
        for validator in validators.iter().filter(|v| v.module_level) {
            resolver
                .by_name
                .entry(validator.name.as_str())
                .or_default()
                .push(Entry { module, validator });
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
        let signature = resolver.signature(entry.module, first, CALL_DEPTH);
        if signature.guards.len() >= HELPER_GUARDS {
            helpers.push((module, name, signature));
        }
    }
    let mut copies = Vec::new();
    for &(path, module, validators) in files {
        for validator in validators {
            let is_preferred = validator.module_level
                && module.is_some_and(|m| {
                    preferred
                        .iter()
                        .any(|p| p.rsplit_once('.') == Some((m, &validator.name)))
                });
            for checked in &validator.checked {
                let signature = resolver.signature(module, checked, CALL_DEPTH);
                let best = helpers
                    .iter()
                    .filter(|(_, name, helper)| {
                        let helper_calls_it =
                            validator.module_level && helper.reaches.contains(&validator.name);
                        !is_preferred
                            && !helper_calls_it
                            && !signature.reaches.contains(*name)
                            && helper.guards.is_subset(&signature.guards)
                            && !resolver.callee_covers(module, checked, &helper.guards)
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
