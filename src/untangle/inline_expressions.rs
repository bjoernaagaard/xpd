//! `untangle/inline-exported-expression`: expressions that recompute the formula of a public
//! module-level function in the same package instead of calling it (dynd/xpd#119).
//!
//! A formula is the final `return` of a public module-level function whose other statements are
//! a docstring, single assignments, guard `if` blocks that raise or return, and bare expression
//! statements. Locals assigned once are substituted back into the returned expression, and the
//! parameters become holes of `inline_helpers::Tree`. Formulas and sites share one
//! normalization: no-op coercions such as `np.asarray(x, dtype=...)`, `.item()` and validator
//! calls on a parameter are stripped, `np.sum(x)` and `x.sum()` meet, `+`/`-` and `*`/`/` chains
//! flatten into unordered signed sums and products, and `np.maximum`/`np.minimum` arguments are
//! unordered. A site matches a formula when they unify, or when the formula is a sum or product
//! whose terms are a sub-multiset of a site sum or product.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::inline_helpers::{
    Tree, UNORDERED, embed_trees, is_unordered, is_variable, names_something, render, tree,
    tree_key, unify, unwrap_parens,
};
use crate::syntax::Node;

/// No-op wrappers whose single positional argument is the value they stand for.
const COERCIONS: &[&str] = &[
    "array",
    "asanyarray",
    "asarray",
    "ascontiguousarray",
    "float",
];
/// Keywords a stripped coercion may pass.
const COERCION_KEYWORDS: &[&str] = &["dtype", "copy", "order"];
/// Reductions whose `NumPy` function and method forms are the same expression.
const REDUCTIONS: &[&str] = &["sum", "mean", "prod", "max", "min"];
/// `NumPy` binary functions whose two arguments commute.
const COMMUTING_CALLS: &[&str] = &["maximum", "minimum", "fmax", "fmin"];
/// Names whose string-literal arguments carry meaning, so the call is never a validator.
const NOT_VALIDATORS: &[&str] = &[
    "getattr",
    "hasattr",
    "setattr",
    "delattr",
    "isinstance",
    "print",
    "format",
    "open",
];
pub(crate) const SUM: &str = "unordered:+";
pub(crate) const PRODUCT: &str = "unordered:*";
/// Module aliases that name no operation of their own.
const NAMESPACES: &[&str] = &[
    "np", "numpy", "math", "scipy", "sp", "linalg", "special", "dtype",
];
/// The fewest distinct named operations of a formula that may match inside any expression of
/// its own subpackage, and of another subpackage.
const NAMED_OPERATIONS: usize = 2;
const FOREIGN_NAMED_OPERATIONS: usize = 3;
/// The fewest operations and parameters of a reported formula.
const FORMULA_OPERATIONS: usize = 2;
const FORMULA_PARAMETERS: usize = 2;
/// How deep local substitution may nest, and the largest tree it may build.
const SUBSTITUTION_DEPTH: usize = 6;
const TREE_NODES: usize = 400;
/// The most terms of a site sum or product searched for a sub-multiset.
const CHAIN_TERMS: usize = 12;

/// One parameter of a formula.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Parameter {
    name: String,
    required: bool,
    keyword_only: bool,
}

/// The normalized return expression of one public module-level function.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Formula {
    name: String,
    line: usize,
    parameters: Vec<Parameter>,
    tree: Tree,
    /// The returned expression before normalization, to leave plain clones to
    /// `untangle/duplicate-definition`.
    plain: Tree,
    /// The formula calls nothing and reads no attribute, so holes match only same-named
    /// expressions.
    operator_only: bool,
    /// How many distinct calls and attributes the formula names. A formula naming none is
    /// operator-only and anchored by parameter names instead.
    named_operations: usize,
    names: BTreeSet<String>,
}

/// One statement-level expression of one function, after local substitution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Site {
    line: usize,
    /// The enclosing module-level function, or `Class.method`.
    owner: String,
    /// The module-level function whose final return this site is.
    return_of: Option<String>,
    tree: Tree,
    names: BTreeSet<String>,
}

/// The formulas and sites of one file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FileExpressions {
    formulas: Vec<Formula>,
    sites: Vec<Site>,
}

impl FileExpressions {
    pub(crate) fn is_empty(&self) -> bool {
        self.formulas.is_empty() && self.sites.is_empty()
    }
}

/// One inline copy of a formula, or one pair of formula functions that compute the same thing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InlineExpression {
    pub(crate) places: Vec<(String, usize)>,
    pub(crate) formula: String,
    pub(crate) message: String,
}

/// What normalization sees of the enclosing function.
struct Scope<'a> {
    holes: &'a [String],
    parameters: &'a [String],
    locals: &'a HashMap<String, Tree>,
}

fn node(kind: &str, text: String, children: Vec<Tree>) -> Tree {
    Tree::Node {
        kind: kind.to_owned(),
        text,
        children,
    }
}

fn size(tree: &Tree) -> usize {
    match tree {
        Tree::Node { children, .. } => 1 + children.iter().map(size).sum::<usize>(),
        _ => 1,
    }
}

fn is_string(node: &Node<'_>) -> bool {
    matches!(&*node.kind(), "string" | "concatenated_string")
}

fn positional_arguments<'t>(call: &Node<'t>) -> Option<(Vec<Node<'t>>, Vec<Node<'t>>)> {
    let arguments = call.field("arguments")?;
    if arguments.kind() != "argument_list" {
        return None;
    }
    let (keywords, positional): (Vec<Node<'t>>, Vec<Node<'t>>) = arguments
        .named_children()
        .filter(|a| !a.kind().contains("comment"))
        .partition(|a| a.kind() == "keyword_argument");
    if positional
        .iter()
        .any(|a| matches!(&*a.kind(), "list_splat" | "dictionary_splat"))
    {
        return None;
    }
    Some((positional, keywords))
}

/// The argument a no-op wrapper stands for: a coercion with one positional argument, `.item()`,
/// or a plain-name validator of a parameter whose other positional arguments are strings.
fn stripped<'t>(call: &Node<'t>, scope: &Scope<'_>) -> Option<Node<'t>> {
    let function = call.field("function")?;
    let (positional, keywords) = positional_arguments(call)?;
    if function.kind() == "attribute"
        && function
            .field("attribute")
            .is_some_and(|a| a.text() == "item")
        && positional.is_empty()
        && keywords.is_empty()
    {
        return function.field("object");
    }
    let callee = crate::python_ast::called_method_name(call)?;
    if COERCIONS.contains(&callee.as_str())
        && let [only] = positional.as_slice()
        && keywords.iter().all(|k| {
            k.field("name")
                .is_some_and(|n| COERCION_KEYWORDS.contains(&n.text().as_ref()))
        })
    {
        return Some(only.clone());
    }
    if function.kind() == "identifier"
        && !NOT_VALIDATORS.contains(&callee.as_str())
        && let [first, rest @ ..] = positional.as_slice()
        && !rest.is_empty()
        && rest.iter().all(is_string)
        && first.kind() == "identifier"
        && scope.parameters.iter().any(|p| *p == first.text())
    {
        return Some(first.clone());
    }
    None
}

/// The reduction a call spells, as `np.sum(x)` or `x.sum()`.
fn reduction<'t>(call: &Node<'t>) -> Option<(String, Node<'t>)> {
    let function = call.field("function")?;
    if function.kind() != "attribute" {
        return None;
    }
    let name = function.field("attribute")?.text().into_owned();
    if !REDUCTIONS.contains(&name.as_str()) {
        return None;
    }
    let object = function.field("object")?;
    let (positional, keywords) = positional_arguments(call)?;
    if !keywords.is_empty() {
        return None;
    }
    match positional.as_slice() {
        [] => Some((name, object)),
        [only] if matches!(&*object.text(), "np" | "numpy") => Some((name, only.clone())),
        _ => None,
    }
}

/// The terms of a sum or factors of a product, opening nested chains of the same kind.
fn terms(tree: Tree, kind: &str, out: &mut Vec<Tree>) {
    match tree {
        Tree::Node {
            kind: k, children, ..
        } if k == kind => out.extend(children),
        other => out.push(other),
    }
}

/// The opposite term: `-x` for a sum, `1 / x` for a product.
fn opposite(tree: Tree, kind: &str) -> Tree {
    let inverse = if kind == SUM { "neg" } else { "inv" };
    match tree {
        Tree::Node {
            kind: k,
            mut children,
            ..
        } if k == inverse && children.len() == 1 => children.remove(0),
        Tree::Node {
            kind: k,
            text,
            children,
        } if k == kind => node(
            kind,
            text,
            children.into_iter().map(|c| opposite(c, kind)).collect(),
        ),
        other => {
            let text = if kind == SUM {
                format!("-({})", render(&other))
            } else {
                format!("1 / ({})", render(&other))
            };
            node(inverse, text, vec![other])
        }
    }
}

fn chain(node_: &Node<'_>, kind: &str, scope: &Scope<'_>) -> Option<Tree> {
    let left = norm(&node_.field("left")?, scope);
    let right = norm(&node_.field("right")?, scope);
    let op = node_.field("operator")?.text().into_owned();
    let mut out = Vec::new();
    terms(left, kind, &mut out);
    let right = if matches!(op.as_str(), "-" | "/") {
        opposite(right, kind)
    } else {
        right
    };
    terms(right, kind, &mut out);
    Some(node(kind, node_.text().into_owned(), out))
}

/// The normalized tree of an expression.
fn norm(node_: &Node<'_>, scope: &Scope<'_>) -> Tree {
    let node_ = unwrap_parens(node_.clone());
    match &*node_.kind() {
        "identifier" if is_variable(&node_) => {
            let text = node_.text();
            if let Some(at) = scope.holes.iter().position(|h| *h == text) {
                return Tree::Hole(at);
            }
            if let Some(local) = scope.locals.get(text.as_ref()) {
                return local.clone();
            }
            return Tree::Leaf(text.into_owned());
        }
        "binary_operator" => {
            let op = node_.field("operator").map(|o| o.text().into_owned());
            let kind = match op.as_deref() {
                Some("+" | "-") => Some(SUM),
                Some("*" | "/") => Some(PRODUCT),
                _ => None,
            };
            if let Some(kind) = kind
                && let Some(tree) = chain(&node_, kind, scope)
            {
                return tree;
            }
        }
        "unary_operator" => {
            if node_.field("operator").is_some_and(|o| o.text() == "-")
                && let Some(argument) = node_.field("argument")
            {
                return opposite(norm(&argument, scope), SUM);
            }
        }
        "call" => {
            if let Some(inner) = stripped(&node_, scope) {
                return norm(&inner, scope);
            }
            if let Some((name, object)) = reduction(&node_) {
                return node(
                    "reduce",
                    node_.text().into_owned(),
                    vec![Tree::Leaf(name), norm(&object, scope)],
                );
            }
            if let Some(callee) = crate::python_ast::called_method_name(&node_)
                && COMMUTING_CALLS.contains(&callee.as_str())
                && let Some((positional, keywords)) = positional_arguments(&node_)
                && positional.len() == 2
                && keywords.is_empty()
            {
                let mut children = vec![Tree::Leaf(callee.clone())];
                children.extend(positional.iter().map(|a| norm(a, scope)));
                return node(
                    &format!("{UNORDERED}{callee}"),
                    node_.text().into_owned(),
                    children,
                );
            }
        }
        _ => {}
    }
    let children: Vec<Tree> = node_
        .children()
        .filter(|c| !c.kind().contains("comment") && c.text() != ",")
        .map(|c| norm(&c, scope))
        .collect();
    if children.is_empty() {
        return Tree::Leaf(node_.text().into_owned());
    }
    node(&node_.kind(), node_.text().into_owned(), children)
}

fn statements<'t>(block: &Node<'t>) -> Vec<Node<'t>> {
    block
        .named_children()
        .filter(|s| !s.kind().contains("comment"))
        .collect()
}

/// The assignment of an expression statement, when it is one.
fn assignment<'t>(statement: &Node<'t>) -> Option<Node<'t>> {
    (statement.kind() == "expression_statement")
        .then(|| statement.named_children().next())
        .flatten()
        .filter(|e| e.kind() == "assignment")
}

/// How often each name is bound in a function, outside nested functions and classes.
fn binding_counts(function: &Node<'_>) -> HashMap<String, usize> {
    fn targets(target: &Node<'_>, counts: &mut HashMap<String, usize>, weight: usize) {
        if target.kind() == "identifier" {
            *counts.entry(target.text().into_owned()).or_default() += weight;
            return;
        }
        for child in target.named_children() {
            targets(&child, counts, weight);
        }
    }
    fn walk(at: &Node<'_>, counts: &mut HashMap<String, usize>) {
        for child in at.children() {
            match &*child.kind() {
                "function_definition" | "class_definition" | "lambda" => continue,
                "assignment" => {
                    if let Some(left) = child.field("left") {
                        targets(&left, counts, 1);
                    }
                }
                "augmented_assignment" | "for_statement" | "for_in_clause" => {
                    if let Some(left) = child.field("left") {
                        targets(&left, counts, 2);
                    }
                }
                "named_expression" => {
                    if let Some(name) = child.field("name") {
                        targets(&name, counts, 2);
                    }
                }
                "as_pattern_target" => targets(&child, counts, 2),
                _ => {}
            }
            walk(&child, counts);
        }
    }
    let mut counts = HashMap::new();
    if let Some(body) = function.field("body") {
        walk(&body, &mut counts);
    }
    counts
}

/// The locals assigned once by top-level statements of the body, each normalized.
fn locals_of(
    function: &Node<'_>,
    holes: &[String],
    parameters: &[String],
) -> HashMap<String, Tree> {
    let counts = binding_counts(function);
    let mut locals: HashMap<String, Tree> = HashMap::new();
    let Some(body) = function.field("body") else {
        return locals;
    };
    for statement in statements(&body) {
        let Some(assign) = assignment(&statement) else {
            continue;
        };
        let (Some(left), Some(right)) = (assign.field("left"), assign.field("right")) else {
            continue;
        };
        let mut bound: Vec<(String, Node<'_>)> = Vec::new();
        if left.kind() == "identifier" {
            bound.push((left.text().into_owned(), right));
        } else if matches!(&*left.kind(), "pattern_list" | "tuple_pattern")
            && right.kind() == "call"
            && crate::python_ast::called_method_name(&right).as_deref() == Some("broadcast_arrays")
            && let Some((positional, keywords)) = positional_arguments(&right)
            && keywords.is_empty()
        {
            let names: Vec<Node<'_>> = left.named_children().collect();
            if names.len() == positional.len() && names.iter().all(|n| n.kind() == "identifier") {
                bound.extend(names.iter().map(|n| n.text().into_owned()).zip(positional));
            }
        }
        for (name, value) in bound {
            if counts.get(&name) != Some(&1) || holes.contains(&name) {
                continue;
            }
            let scope = Scope {
                holes,
                parameters,
                locals: &locals,
            };
            let tree = norm(&value, &scope);
            if size(&tree) <= TREE_NODES && depth(&tree) <= SUBSTITUTION_DEPTH * 8 {
                locals.insert(name, tree);
            }
        }
    }
    locals
}

fn depth(tree: &Tree) -> usize {
    match tree {
        Tree::Node { children, .. } => 1 + children.iter().map(depth).max().unwrap_or(0),
        _ => 1,
    }
}

fn parameters(function: &Node<'_>) -> Option<Vec<Parameter>> {
    let list = function.field("parameters")?;
    let mut out = Vec::new();
    let mut keyword_only = false;
    for p in list.named_children() {
        let (name, required) = match &*p.kind() {
            "identifier" => (p.text().into_owned(), true),
            "typed_parameter" => (
                p.named_children()
                    .find(|c| c.kind() == "identifier")?
                    .text()
                    .into_owned(),
                true,
            ),
            "default_parameter" | "typed_default_parameter" => {
                (p.field("name")?.text().into_owned(), false)
            }
            "keyword_separator" => {
                keyword_only = true;
                continue;
            }
            "positional_separator" => continue,
            _ => return None,
        };
        out.push(Parameter {
            name,
            required,
            keyword_only,
        });
    }
    Some(out)
}

/// Whether a statement may precede a formula's return: a docstring, an assignment, a bare
/// expression, or an `if` without `else` whose block ends by raising or returning.
fn is_preamble(statement: &Node<'_>) -> bool {
    match &*statement.kind() {
        "expression_statement" | "pass_statement" | "assert_statement" => true,
        "if_statement" => {
            statement.field("alternative").is_none()
                && statement.field("consequence").is_some_and(|block| {
                    statements(&block)
                        .last()
                        .is_some_and(|last| match &*last.kind() {
                            "raise_statement" => true,
                            "return_statement" => {
                                last.named_children().next().is_none_or(|value| {
                                    matches!(
                                        &*value.kind(),
                                        "integer" | "float" | "true" | "false" | "none" | "string"
                                    )
                                })
                            }
                            _ => false,
                        })
                })
        }
        _ => false,
    }
}

fn operations(tree: &Tree) -> usize {
    match tree {
        Tree::Node { kind, children, .. } => {
            let own = match kind.as_str() {
                "call" | "reduce" | "binary_operator" | "subscript" => 1,
                SUM | PRODUCT => children.len().saturating_sub(1),
                k if is_unordered(k) => 1,
                _ => 0,
            };
            own + children.iter().map(operations).sum::<usize>()
        }
        _ => 0,
    }
}

/// The names of the calls, reductions and attributes a tree uses, without module aliases.
fn operation_names(tree: &Tree, out: &mut BTreeSet<String>) {
    let Tree::Node { kind, children, .. } = tree else {
        return;
    };
    let named = match kind.as_str() {
        "reduce" => children.first(),
        k if is_unordered(k) && k != SUM && k != PRODUCT => children.first(),
        "call" => children.first().map(|function| match function {
            Tree::Node { children, .. } => children.last().unwrap_or(function),
            _ => function,
        }),
        "attribute" => children.last(),
        _ => None,
    };
    if let Some(Tree::Leaf(name)) = named
        && !NAMESPACES.contains(&name.as_str())
    {
        out.insert(name.clone());
    }
    for child in children {
        operation_names(child, out);
    }
}

fn holes_read(tree: &Tree, out: &mut BTreeSet<usize>) {
    match tree {
        Tree::Hole(at) => {
            out.insert(*at);
        }
        Tree::Node { children, .. } => children.iter().for_each(|c| holes_read(c, out)),
        Tree::Leaf(_) => {}
    }
}

fn names_of(tree: &Tree, out: &mut BTreeSet<String>) {
    match tree {
        Tree::Leaf(text) => {
            if names_something(tree) {
                out.insert(text.clone());
            }
        }
        Tree::Node { children, .. } => children.iter().for_each(|c| names_of(c, out)),
        Tree::Hole(_) => {}
    }
}

/// Replaces each hole with the name of its parameter.
fn anchored(tree: &Tree, parameters: &[Parameter]) -> Tree {
    match tree {
        Tree::Hole(at) => Tree::Leaf(parameters[*at].name.clone()),
        Tree::Leaf(_) => tree.clone(),
        Tree::Node {
            kind,
            text,
            children,
        } => node(
            kind,
            text.clone(),
            children.iter().map(|c| anchored(c, parameters)).collect(),
        ),
    }
}

/// The parameters of a function whose body is a formula preamble and a final `return`, with the
/// returned expression before and after normalization. Parameters are the holes.
fn normalized_return<'t>(function: &Node<'t>) -> Option<(Vec<Parameter>, Node<'t>, Tree)> {
    let params = parameters(function)?;
    let body = function.field("body")?;
    let all = statements(&body);
    let (last, preamble) = all.split_last()?;
    if last.kind() != "return_statement" || !preamble.iter().all(is_preamble) {
        return None;
    }
    let returned = last.named_children().next()?;
    let holes: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
    let locals = locals_of(function, &holes, &holes);
    let scope = Scope {
        holes: &holes,
        parameters: &holes,
        locals: &locals,
    };
    let tree = norm(&returned, &scope);
    Some((params, returned, tree))
}

/// The normalized return expression of any function, public or private, with its parameter
/// count: locals substituted, coercions stripped, sums and products flattened and unordered.
/// `xpd index` turns it into the canonical return expression that `find(duplicates)` tests for
/// numeric identity (dynd/xpd#126).
pub(crate) fn return_expression(function: &Node<'_>) -> Option<(usize, Tree)> {
    let (params, _, tree) = normalized_return(function)?;
    Some((params.len(), tree))
}

fn formula_of(function: &Node<'_>) -> Option<Formula> {
    let name = function.field("name")?.text().into_owned();
    if name.starts_with('_') {
        return None;
    }
    let (params, returned, formula) = normalized_return(function)?;
    let holes: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
    let mut read = BTreeSet::new();
    holes_read(&formula, &mut read);
    let complete = params
        .iter()
        .enumerate()
        .all(|(at, p)| !p.required || read.contains(&at));
    if operations(&formula) < FORMULA_OPERATIONS || read.len() < FORMULA_PARAMETERS || !complete {
        return None;
    }
    let operator_only = !names_something(&formula);
    let mut names = BTreeSet::new();
    names_of(&formula, &mut names);
    if operator_only {
        for at in &read {
            names.insert(params[*at].name.clone());
        }
    }
    let mut operations_named = BTreeSet::new();
    operation_names(&formula, &mut operations_named);
    Some(Formula {
        named_operations: operations_named.len(),
        name,
        line: function.start_pos().line() + 1,
        plain: tree(&returned, &holes),
        tree: formula,
        parameters: params,
        operator_only,
        names,
    })
}

fn collect_sites(function: &Node<'_>, owner: &str, module_level: bool, sites: &mut Vec<Site>) {
    let parameters: Vec<String> = parameters(function)
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.name)
        .collect();
    let locals = locals_of(function, &[], &parameters);
    let scope = Scope {
        holes: &[],
        parameters: &parameters,
        locals: &locals,
    };
    let Some(body) = function.field("body") else {
        return;
    };
    let final_return = statements(&body)
        .last()
        .filter(|s| s.kind() == "return_statement")
        .map(Node::range);
    let return_of = final_return
        .filter(|_| module_level)
        .map(|range| (owner, range));
    walk_sites(&body, owner, return_of.as_ref(), &scope, sites);
}

/// Records a site for every return value, assignment value and bare expression under `at`.
fn walk_sites(
    at: &Node<'_>,
    owner: &str,
    return_of: Option<&(&str, std::ops::Range<usize>)>,
    scope: &Scope<'_>,
    sites: &mut Vec<Site>,
) {
    for child in at.named_children() {
        let expression = match &*child.kind() {
            "function_definition" | "class_definition" | "decorated_definition" => continue,
            "return_statement" => child.named_children().next(),
            "expression_statement" => child.named_children().next().and_then(|e| {
                if e.kind() == "assignment" {
                    e.field("right")
                } else {
                    Some(e)
                }
            }),
            _ => None,
        };
        if let Some(expression) = expression {
            let tree = norm(&expression, scope);
            if size(&tree) <= TREE_NODES * 4 {
                let mut names = BTreeSet::new();
                names_of(&tree, &mut names);
                let whole = return_of
                    .filter(|(_, range)| *range == child.range())
                    .map(|(name, _)| (*name).to_owned());
                sites.push(Site {
                    line: child.start_pos().line() + 1,
                    owner: owner.to_owned(),
                    return_of: whole,
                    tree,
                    names,
                });
            }
            continue;
        }
        walk_sites(&child, owner, return_of, scope, sites);
    }
}

fn definitions<'t>(block: &Node<'t>) -> Vec<Node<'t>> {
    block
        .named_children()
        .filter_map(|n| match &*n.kind() {
            "decorated_definition" => n.field("definition"),
            _ => Some(n),
        })
        .filter(|n| matches!(&*n.kind(), "function_definition" | "class_definition"))
        .collect()
}

/// The formulas and sites of one parsed Python file.
pub(crate) fn file_expressions(root: &Node<'_>) -> FileExpressions {
    let mut out = FileExpressions::default();
    for definition in definitions(root) {
        let Some(name) = definition.field("name").map(|n| n.text().into_owned()) else {
            continue;
        };
        if definition.kind() == "function_definition" {
            if let Some(formula) = formula_of(&definition) {
                out.formulas.push(formula);
            }
            collect_sites(&definition, &name, true, &mut out.sites);
        } else if let Some(body) = definition.field("body") {
            for method in definitions(&body)
                .into_iter()
                .filter(|m| m.kind() == "function_definition")
            {
                let Some(method_name) = method.field("name").map(|n| n.text().into_owned()) else {
                    continue;
                };
                collect_sites(
                    &method,
                    &format!("{name}.{method_name}"),
                    false,
                    &mut out.sites,
                );
            }
        }
    }
    out
}

/// A formula with the module that defines it.
struct Candidate<'f> {
    path: &'f str,
    module: &'f str,
    formula: &'f Formula,
    /// The template to unify: holes for formulas that name something, parameter names for
    /// operator-only formulas.
    template: Tree,
}

fn package_of(module: &str) -> &str {
    module.split('.').next().unwrap_or(module)
}

fn subpackage_of(module: &str) -> &str {
    module.rsplit_once('.').map_or(module, |(parent, _)| parent)
}

/// Whether a formula may match inside any expression of `module`: it is operator-only and so
/// anchored by parameter names, or it names enough distinct operations for the distance.
fn is_distinctive(candidate: &Candidate<'_>, module: &str) -> bool {
    let needed = if subpackage_of(candidate.module) == subpackage_of(module) {
        NAMED_OPERATIONS
    } else {
        FOREIGN_NAMED_OPERATIONS
    };
    candidate.formula.operator_only || candidate.formula.named_operations >= needed
}

/// Whether every hole binds a distinct expression.
fn binds_distinct(binds: &[Option<&Tree>]) -> bool {
    let bound: Vec<String> = binds
        .iter()
        .flatten()
        .map(|tree| {
            let mut key = String::new();
            tree_key(tree, &mut key);
            key
        })
        .collect();
    bound.iter().collect::<BTreeSet<_>>().len() == bound.len()
}

/// Whether `template` matches `site` as a whole or as a sub-multiset of a sum or product.
fn matches_at<'s>(template: &Tree, site: &'s Tree, binds: &mut Vec<Option<&'s Tree>>) -> bool {
    let saved = binds.clone();
    if unify(template, site, binds) {
        return true;
    }
    *binds = saved.clone();
    if let (
        Tree::Node {
            kind: tk,
            children: tc,
            ..
        },
        Tree::Node {
            kind: sk,
            children: sc,
            ..
        },
    ) = (template, site)
        && tk == sk
        && (tk == SUM || tk == PRODUCT)
        && tc.len() < sc.len()
        && sc.len() <= CHAIN_TERMS
    {
        if embed_trees(tc, sc, binds, &mut vec![false; sc.len()]) {
            return true;
        }
        *binds = saved;
    }
    false
}

/// The first subtree of `site` that `template` matches, with its bindings.
fn find_in<'s>(
    template: &Tree,
    site: &'s Tree,
    holes: usize,
) -> Option<(&'s Tree, Vec<Option<&'s Tree>>)> {
    let mut binds = vec![None; holes];
    if matches_at(template, site, &mut binds) {
        return Some((site, binds));
    }
    if let Tree::Node { children, .. } = site {
        return children.iter().find_map(|c| find_in(template, c, holes));
    }
    None
}

/// The suggested call, with arguments in parameter order and keywords after a skipped one.
fn call_text(candidate: &Candidate<'_>, binds: &[Option<&Tree>]) -> Option<String> {
    let formula = candidate.formula;
    let mut args = Vec::new();
    let mut keywords = false;
    for (at, parameter) in formula.parameters.iter().enumerate() {
        let value = if formula.operator_only {
            holes_in(&candidate.template)
                .contains(&parameter.name)
                .then(|| parameter.name.clone())
        } else {
            binds.get(at).copied().flatten().map(render)
        };
        match value {
            Some(value) if keywords || parameter.keyword_only => {
                args.push(format!("{}={value}", parameter.name));
            }
            Some(value) => args.push(value),
            None if parameter.required => return None,
            None => keywords = true,
        }
    }
    Some(format!("{}({})", formula.name, args.join(", ")))
}

fn holes_in(template: &Tree) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    names_of(template, &mut names);
    names
}

fn plain_clones(a: &Formula, b: &Formula) -> bool {
    let mut forward = vec![None; a.parameters.len()];
    let mut backward = vec![None; b.parameters.len()];
    unify(&a.plain, &b.plain, &mut forward) && unify(&b.plain, &a.plain, &mut backward)
}

fn same_formula(a: &Formula, b: &Formula) -> bool {
    let mut forward = vec![None; a.parameters.len()];
    let mut backward = vec![None; b.parameters.len()];
    unify(&a.tree, &b.tree, &mut forward) && unify(&b.tree, &a.tree, &mut backward)
}

/// The formula's shape with holes erased, so formulas that may be equal share a key.
fn erased_key(tree: &Tree) -> String {
    fn erase(tree: &Tree) -> Tree {
        match tree {
            Tree::Hole(_) => Tree::Leaf("?".to_owned()),
            Tree::Leaf(_) => tree.clone(),
            Tree::Node {
                kind,
                text,
                children,
            } => node(kind, text.clone(), children.iter().map(erase).collect()),
        }
    }
    let mut key = String::new();
    tree_key(&erase(tree), &mut key);
    key
}

/// Reports sites of `files` that recompute a formula of any file in the same top-level
/// package, and pairs of formula functions that compute the same thing. Within one function,
/// a formula contained in another reported formula is left out. Each input is a file's
/// shown path, its dotted module name, and its expressions.
pub(crate) fn inline_expressions(
    files: &[(&str, Option<&str>, &FileExpressions)],
) -> Vec<InlineExpression> {
    let mut candidates: Vec<Candidate<'_>> = Vec::new();
    for &(path, module, expressions) in files {
        let Some(module) = module else {
            continue;
        };
        for formula in &expressions.formulas {
            let template = if formula.operator_only {
                anchored(&formula.tree, &formula.parameters)
            } else {
                formula.tree.clone()
            };
            candidates.push(Candidate {
                path,
                module,
                formula,
                template,
            });
        }
    }
    if candidates.is_empty() {
        return Vec::new();
    }
    let mut found = Vec::new();

    let mut equal: HashSet<(usize, usize)> = HashSet::new();
    let mut by_shape: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (at, candidate) in candidates.iter().enumerate() {
        by_shape
            .entry(erased_key(&candidate.formula.tree))
            .or_default()
            .push(at);
    }
    for group in by_shape.values() {
        for (i, &a) in group.iter().enumerate() {
            for &b in &group[i + 1..] {
                let (x, y) = (&candidates[a], &candidates[b]);
                if package_of(x.module) != package_of(y.module)
                    || !same_formula(x.formula, y.formula)
                {
                    continue;
                }
                equal.insert((a, b));
                equal.insert((b, a));
                if plain_clones(x.formula, y.formula)
                    || !is_distinctive(x, y.module)
                    || (x.formula.operator_only && x.module != y.module)
                {
                    continue;
                }
                found.push(InlineExpression {
                    places: vec![
                        (x.path.to_owned(), x.formula.line),
                        (y.path.to_owned(), y.formula.line),
                    ],
                    formula: x.formula.name.clone(),
                    message: format!(
                        "`{}` in `{}` and `{}` in `{}` compute the same formula once no-op \
                         coercions and local names are unfolded. Keep one and call it from \
                         the other.",
                        x.formula.name, x.module, y.formula.name, y.module
                    ),
                });
            }
        }
    }

    for &(path, module, expressions) in files {
        let Some(module) = module else {
            continue;
        };
        let mut reported: BTreeMap<&str, Vec<(usize, InlineExpression)>> = BTreeMap::new();
        for site in &expressions.sites {
            for (at, candidate) in candidates.iter().enumerate() {
                let formula = candidate.formula;
                if package_of(candidate.module) != package_of(module)
                    || (candidate.module == module && site.owner == formula.name)
                    || !formula.names.is_subset(&site.names)
                {
                    continue;
                }
                let owner_formula = site.return_of.as_deref().and_then(|name| {
                    candidates
                        .iter()
                        .position(|c| c.module == module && c.formula.name == name)
                });
                let Some((matched, binds)) =
                    find_in(&candidate.template, &site.tree, formula.parameters.len())
                else {
                    continue;
                };
                let whole = unify_whole(candidate, matched);
                let root = std::ptr::eq(matched, &raw const site.tree);
                let wraps = whole
                    && root
                    && owner_formula.is_some()
                    && subpackage_of(candidate.module) == subpackage_of(module);
                if !(is_distinctive(candidate, module) || wraps)
                    || !binds.iter().flatten().all(|bound| is_operand(bound, wraps))
                    || !binds_distinct(&binds)
                {
                    continue;
                }
                if let Some(owner) = owner_formula
                    && whole
                    && root
                    && equal.contains(&(owner, at))
                {
                    continue;
                }
                let Some(call) = call_text(candidate, &binds) else {
                    continue;
                };
                let entry = reported.entry(site.owner.as_str()).or_default();
                if entry.iter().any(|(seen, _)| *seen == at) {
                    continue;
                }
                let part = if whole {
                    ""
                } else {
                    " as part of a longer sum or product"
                };
                entry.push((
                    at,
                    InlineExpression {
                        places: vec![(path.to_owned(), site.line)],
                        formula: formula.name.clone(),
                        message: format!(
                            "This expression recomputes `{}` from `{}`{part}. Call `{call}` \
                             instead.",
                            formula.name, candidate.module
                        ),
                    },
                ));
            }
        }
        for matches in reported.into_values() {
            let kept: Vec<&(usize, InlineExpression)> = matches
                .iter()
                .filter(|(at, _)| {
                    !matches.iter().any(|(other, _)| {
                        other != at
                            && find_in(
                                &candidates[*at].template,
                                &candidates[*other].formula.tree,
                                candidates[*at].formula.parameters.len(),
                            )
                            .is_some()
                    })
                })
                .collect();
            found.extend(kept.into_iter().map(|(_, m)| m.clone()));
        }
    }
    found.sort_by(|a, b| a.places.cmp(&b.places));
    found
}

/// Whether a hole may bind this subtree: a name, attribute, subscript or literal, or a call
/// when the whole return of another formula function wraps the formula.
fn is_operand(bound: &Tree, calls: bool) -> bool {
    match bound {
        Tree::Leaf(_) => true,
        Tree::Node { kind, .. } => {
            matches!(
                kind.as_str(),
                "attribute" | "subscript" | "integer" | "float" | "string" | "true" | "false"
            ) || (calls && kind == "call")
        }
        Tree::Hole(_) => false,
    }
}

fn unify_whole(candidate: &Candidate<'_>, matched: &Tree) -> bool {
    let mut binds = vec![None; candidate.formula.parameters.len()];
    unify(&candidate.template, matched, &mut binds)
}

#[cfg(test)]
#[path = "../../tests/unit/inline_exported_expression.rs"]
mod inline_exported_expression_tests;
