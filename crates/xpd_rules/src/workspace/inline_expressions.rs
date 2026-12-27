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
use std::ops::Range;

use serde::{Deserialize, Serialize};

use super::inline_helpers::{
    Tree, UNORDERED, embed_trees, is_unordered, is_variable, names_something, render, tree,
    tree_key, unify, unwrap_parens,
};
use xpd_python::query::called_method_name;
use xpd_python::{PyNode, SynField, SynKind, SyntaxView};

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
pub const SUM: &str = "unordered:+";
pub const PRODUCT: &str = "unordered:*";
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
/// The shortest name or docstring word that counts as shared context.
const CONTEXT_WORD: usize = 3;
/// Name and docstring words too common to show that two functions compute related things:
/// English function words, docstring boilerplate, and the names of the operations themselves.
const STOPWORDS: &[&str] = &[
    "abs",
    "across",
    "after",
    "all",
    "also",
    "and",
    "any",
    "are",
    "array",
    "arraylike",
    "arrays",
    "average",
    "base",
    "based",
    "before",
    "between",
    "both",
    "but",
    "can",
    "compute",
    "computed",
    "computes",
    "default",
    "does",
    "each",
    "else",
    "error",
    "exp",
    "false",
    "float",
    "for",
    "from",
    "function",
    "given",
    "has",
    "have",
    "helper",
    "into",
    "its",
    "log",
    "max",
    "may",
    "mean",
    "min",
    "must",
    "ndarray",
    "none",
    "not",
    "notes",
    "numpy",
    "one",
    "only",
    "other",
    "otherwise",
    "over",
    "parameters",
    "per",
    "positive",
    "raise",
    "raises",
    "references",
    "requires",
    "return",
    "returns",
    "same",
    "see",
    "shape",
    "sqrt",
    "strictly",
    "such",
    "sum",
    "than",
    "that",
    "the",
    "then",
    "this",
    "total",
    "true",
    "two",
    "under",
    "use",
    "uses",
    "using",
    "value",
    "values",
    "via",
    "when",
    "where",
    "which",
    "with",
    "without",
];

/// One parameter of a formula.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Parameter {
    name: String,
    required: bool,
    keyword_only: bool,
}

/// The normalized return expression of one public module-level function.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Formula {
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
    /// The words of the function's name and docstring, without stopwords (dynd/xpd#128).
    #[serde(default)]
    context: BTreeSet<String>,
}

/// One statement-level expression of one function, after local substitution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Site {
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
pub struct FileExpressions {
    formulas: Vec<Formula>,
    sites: Vec<Site>,
    /// The name and docstring words of each site owner (dynd/xpd#128).
    #[serde(default)]
    contexts: BTreeMap<String, BTreeSet<String>>,
}

impl FileExpressions {
    pub fn is_empty(&self) -> bool {
        self.formulas.is_empty() && self.sites.is_empty()
    }
}

/// One inline copy of a formula, or one pair of formula functions that compute the same thing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineExpression {
    pub places: Vec<(String, usize)>,
    pub formula: String,
    /// The shown path of the file that defines the formula, for an inline copy, which its
    /// executable fix reads (dynd/xpd#129). `None` for a pair.
    pub formula_path: Option<String>,
    pub message: String,
}

/// What normalization sees of the enclosing function.
struct Scope<'a> {
    holes: &'a [String],
    parameters: &'a [String],
    locals: &'a HashMap<String, Tree>,
}

/// The words of `text` that are not stopwords, lowercased. Digits split words, so
/// `black76_call` gives `black` and `call`.
fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_ascii_alphabetic())
        .map(str::to_ascii_lowercase)
        .filter(|word| word.len() >= CONTEXT_WORD && !STOPWORDS.contains(&word.as_str()))
}

/// The words of a function's name and docstring.
fn context_of(function: PyNode<'_>) -> BTreeSet<String> {
    let name = function.field(SynField::Name).map(|n| n.text().to_owned());
    let docstring = function
        .field(SynField::Body)
        .and_then(|body| statements(body).into_iter().next())
        .filter(|first| first.kind() == SynKind::ExpressionStatement)
        .and_then(|first| first.named_children().next())
        .filter(|value| is_string(*value))
        .map(|doc| doc.text().to_owned());
    name.iter()
        .chain(&docstring)
        .flat_map(|text| words(text))
        .collect()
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

fn is_string(node: PyNode<'_>) -> bool {
    matches!(node.kind(), SynKind::String | SynKind::ConcatenatedString)
}

fn positional_arguments<'t>(call: PyNode<'t>) -> Option<(Vec<PyNode<'t>>, Vec<PyNode<'t>>)> {
    let arguments = call.field(SynField::Arguments)?;
    if arguments.kind() != SynKind::ArgumentList {
        return None;
    }
    let (keywords, positional): (Vec<PyNode<'t>>, Vec<PyNode<'t>>) = arguments
        .named_children()
        .filter(|a| a.kind() != SynKind::Comment)
        .partition(|a| a.kind() == SynKind::KeywordArgument);
    if positional
        .iter()
        .any(|a| matches!(a.kind(), SynKind::ListSplat | SynKind::DictionarySplat))
    {
        return None;
    }
    Some((positional, keywords))
}

/// The argument of a no-op numeric wrapper (`np.asarray`, `np.array`, `float`, and similar
/// calls with one positional argument and only coercion keywords) or zero-argument `.item()`.
pub fn stripped_wrapper(call: PyNode<'_>) -> Option<PyNode<'_>> {
    if call.kind() != SynKind::Call {
        return None;
    }
    let function = call.field(SynField::Function)?;
    let (positional, keywords) = positional_arguments(call)?;
    if function.kind() == SynKind::Attribute
        && function
            .field(SynField::Attribute)
            .is_some_and(|a| a.text() == "item")
        && positional.is_empty()
        && keywords.is_empty()
    {
        return function.field(SynField::Object);
    }
    let callee = called_method_name(call)?;
    if COERCIONS.contains(&callee)
        && let [only] = positional.as_slice()
        && keywords.iter().all(|k| {
            k.field(SynField::Name)
                .is_some_and(|n| COERCION_KEYWORDS.contains(&n.text()))
        })
    {
        return Some(*only);
    }
    None
}

/// The argument a no-op wrapper stands for: a coercion with one positional argument, `.item()`,
/// or a plain-name validator of a parameter whose other positional arguments are strings.
fn stripped<'t>(call: PyNode<'t>, scope: &Scope<'_>) -> Option<PyNode<'t>> {
    if let Some(inner) = stripped_wrapper(call) {
        return Some(inner);
    }
    let function = call.field(SynField::Function)?;
    let (positional, _) = positional_arguments(call)?;
    let callee = called_method_name(call)?;
    if function.kind() == SynKind::Identifier
        && !NOT_VALIDATORS.contains(&callee)
        && let [first, rest @ ..] = positional.as_slice()
        && !rest.is_empty()
        && rest.iter().all(|a| is_string(*a))
        && first.kind() == SynKind::Identifier
        && scope.parameters.iter().any(|p| *p == first.text())
    {
        return Some(*first);
    }
    None
}

/// The reduction a call spells, as `np.sum(x)` or `x.sum()`.
fn reduction(call: PyNode<'_>) -> Option<(String, PyNode<'_>)> {
    let function = call.field(SynField::Function)?;
    if function.kind() != SynKind::Attribute {
        return None;
    }
    let name = function.field(SynField::Attribute)?.text().to_owned();
    if !REDUCTIONS.contains(&name.as_str()) {
        return None;
    }
    let object = function.field(SynField::Object)?;
    let (positional, keywords) = positional_arguments(call)?;
    if !keywords.is_empty() {
        return None;
    }
    match positional.as_slice() {
        [] => Some((name, object)),
        [only] if matches!(object.text(), "np" | "numpy") => Some((name, *only)),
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

fn chain(node_: PyNode<'_>, kind: &str, scope: &Scope<'_>) -> Option<Tree> {
    let left = norm(node_.field(SynField::Left)?, scope);
    let right = norm(node_.field(SynField::Right)?, scope);
    let op = node_.field(SynField::Operator)?.text().to_owned();
    let mut out = Vec::new();
    terms(left, kind, &mut out);
    let right = if matches!(op.as_str(), "-" | "/") {
        opposite(right, kind)
    } else {
        right
    };
    terms(right, kind, &mut out);
    Some(node(kind, node_.text().to_owned(), out))
}

/// The normalized tree of an expression.
fn norm(node_: PyNode<'_>, scope: &Scope<'_>) -> Tree {
    let node_ = unwrap_parens(node_);
    match node_.kind() {
        SynKind::Identifier if is_variable(node_) => {
            let text = node_.text();
            if let Some(at) = scope.holes.iter().position(|h| *h == text) {
                return Tree::Hole(at);
            }
            if let Some(local) = scope.locals.get(text) {
                return local.clone();
            }
            return Tree::Leaf(text.to_owned());
        }
        SynKind::BinaryOperator => {
            let op = node_.field(SynField::Operator).map(|o| o.text().to_owned());
            let kind = match op.as_deref() {
                Some("+" | "-") => Some(SUM),
                Some("*" | "/") => Some(PRODUCT),
                _ => None,
            };
            if let Some(kind) = kind
                && let Some(tree) = chain(node_, kind, scope)
            {
                return tree;
            }
        }
        SynKind::UnaryOperator => {
            if node_
                .field(SynField::Operator)
                .is_some_and(|o| o.text() == "-")
                && let Some(argument) = node_.field(SynField::Argument)
            {
                return opposite(norm(argument, scope), SUM);
            }
        }
        SynKind::Call => {
            if let Some(inner) = stripped(node_, scope) {
                return norm(inner, scope);
            }
            if let Some((name, object)) = reduction(node_) {
                return node(
                    "reduce",
                    node_.text().to_owned(),
                    vec![Tree::Leaf(name), norm(object, scope)],
                );
            }
            if let Some(callee) = called_method_name(node_)
                && COMMUTING_CALLS.contains(&callee)
                && let Some((positional, keywords)) = positional_arguments(node_)
                && positional.len() == 2
                && keywords.is_empty()
            {
                let mut children = vec![Tree::Leaf(callee.to_owned())];
                children.extend(positional.iter().map(|a| norm(*a, scope)));
                return node(
                    &format!("{UNORDERED}{callee}"),
                    node_.text().to_owned(),
                    children,
                );
            }
        }
        _ => {}
    }
    let children: Vec<Tree> = node_
        .children()
        .filter(|c| c.kind() != SynKind::Comment && c.text() != ",")
        .map(|c| norm(c, scope))
        .collect();
    if children.is_empty() {
        return Tree::Leaf(node_.text().to_owned());
    }
    node(node_.kind().name(), node_.text().to_owned(), children)
}

fn statements(block: PyNode<'_>) -> Vec<PyNode<'_>> {
    block
        .named_children()
        .filter(|s| s.kind() != SynKind::Comment)
        .collect()
}

/// The assignment of an expression statement, when it is one.
fn assignment(statement: PyNode<'_>) -> Option<PyNode<'_>> {
    (statement.kind() == SynKind::ExpressionStatement)
        .then(|| statement.named_children().next())
        .flatten()
        .filter(|e| e.kind() == SynKind::Assignment)
}

/// How often each name is bound in a function, outside nested functions and classes.
fn binding_counts(function: PyNode<'_>) -> HashMap<String, usize> {
    fn targets(target: PyNode<'_>, counts: &mut HashMap<String, usize>, weight: usize) {
        if target.kind() == SynKind::Identifier {
            *counts.entry(target.text().to_owned()).or_default() += weight;
            return;
        }
        for child in target.named_children() {
            targets(child, counts, weight);
        }
    }
    fn walk(at: PyNode<'_>, counts: &mut HashMap<String, usize>) {
        for child in at.children() {
            match child.kind() {
                SynKind::FunctionDefinition | SynKind::ClassDefinition | SynKind::Lambda => {
                    continue;
                }
                SynKind::Assignment => {
                    if let Some(left) = child.field(SynField::Left) {
                        targets(left, counts, 1);
                    }
                }
                SynKind::AugmentedAssignment | SynKind::ForStatement | SynKind::ForInClause => {
                    if let Some(left) = child.field(SynField::Left) {
                        targets(left, counts, 2);
                    }
                }
                SynKind::NamedExpression => {
                    if let Some(name) = child.field(SynField::Name) {
                        targets(name, counts, 2);
                    }
                }
                SynKind::AsPatternTarget => targets(child, counts, 2),
                _ => {}
            }
            walk(child, counts);
        }
    }
    let mut counts = HashMap::new();
    if let Some(body) = function.field(SynField::Body) {
        walk(body, &mut counts);
    }
    counts
}

/// The locals assigned once by top-level statements of the body, each normalized.
fn locals_of(
    function: PyNode<'_>,
    holes: &[String],
    parameters: &[String],
) -> HashMap<String, Tree> {
    let counts = binding_counts(function);
    let mut locals: HashMap<String, Tree> = HashMap::new();
    let Some(body) = function.field(SynField::Body) else {
        return locals;
    };
    for statement in statements(body) {
        let Some(assign) = assignment(statement) else {
            continue;
        };
        let (Some(left), Some(right)) =
            (assign.field(SynField::Left), assign.field(SynField::Right))
        else {
            continue;
        };
        let mut bound: Vec<(String, PyNode<'_>)> = Vec::new();
        if left.kind() == SynKind::Identifier {
            bound.push((left.text().to_owned(), right));
        } else if matches!(left.kind(), SynKind::PatternList | SynKind::TuplePattern)
            && right.kind() == SynKind::Call
            && called_method_name(right) == Some("broadcast_arrays")
            && let Some((positional, keywords)) = positional_arguments(right)
            && keywords.is_empty()
        {
            let names: Vec<PyNode<'_>> = left.named_children().collect();
            if names.len() == positional.len()
                && names.iter().all(|n| n.kind() == SynKind::Identifier)
            {
                bound.extend(names.iter().map(|n| n.text().to_owned()).zip(positional));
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
            let tree = norm(value, &scope);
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

fn parameters(function: PyNode<'_>) -> Option<Vec<Parameter>> {
    let list = function.field(SynField::Parameters)?;
    let mut out = Vec::new();
    let mut keyword_only = false;
    for p in list.named_children() {
        let (name, required) = match p.kind() {
            SynKind::Identifier => (p.text().to_owned(), true),
            SynKind::TypedParameter => (
                p.named_children()
                    .find(|c| c.kind() == SynKind::Identifier)?
                    .text()
                    .to_owned(),
                true,
            ),
            SynKind::DefaultParameter | SynKind::TypedDefaultParameter => {
                (p.field(SynField::Name)?.text().to_owned(), false)
            }
            SynKind::KeywordSeparator => {
                keyword_only = true;
                continue;
            }
            SynKind::PositionalSeparator => continue,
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
fn is_preamble(statement: PyNode<'_>) -> bool {
    match statement.kind() {
        SynKind::ExpressionStatement | SynKind::PassStatement | SynKind::AssertStatement => true,
        SynKind::IfStatement => {
            statement.field(SynField::Alternative).is_none()
                && statement.field(SynField::Consequence).is_some_and(|block| {
                    statements(block)
                        .last()
                        .is_some_and(|last| match last.kind() {
                            SynKind::RaiseStatement => true,
                            SynKind::ReturnStatement => {
                                last.named_children().next().is_none_or(|value| {
                                    matches!(
                                        value.kind(),
                                        SynKind::Integer
                                            | SynKind::Float
                                            | SynKind::True
                                            | SynKind::False
                                            | SynKind::NoneLiteral
                                            | SynKind::String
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
fn normalized_return(function: PyNode<'_>) -> Option<(Vec<Parameter>, PyNode<'_>, Tree)> {
    let params = parameters(function)?;
    let body = function.field(SynField::Body)?;
    let all = statements(body);
    let (last, preamble) = all.split_last()?;
    if last.kind() != SynKind::ReturnStatement || !preamble.iter().all(|s| is_preamble(*s)) {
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
    let tree = norm(returned, &scope);
    Some((params, returned, tree))
}

/// The normalized return expression of any function, public or private, with its parameter
/// count: locals substituted, coercions stripped, sums and products flattened and unordered.
/// `xpd index` turns it into the canonical return expression that `find(duplicates)` tests for
/// numeric identity (dynd/xpd#126).
pub fn return_expression(function: PyNode<'_>) -> Option<(usize, Tree)> {
    let (params, _, tree) = normalized_return(function)?;
    Some((params.len(), tree))
}

fn formula_of(function: PyNode<'_>) -> Option<Formula> {
    let name = function.field(SynField::Name)?.text().to_owned();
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
        line: function.line(),
        plain: tree(returned, &holes),
        tree: formula,
        parameters: params,
        operator_only,
        names,
        context: context_of(function),
    })
}

fn parameter_names(function: PyNode<'_>) -> Vec<String> {
    parameters(function)
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.name)
        .collect()
}

fn collect_sites(function: PyNode<'_>, owner: &str, module_level: bool, sites: &mut Vec<Site>) {
    let parameters = parameter_names(function);
    let locals = locals_of(function, &[], &parameters);
    let scope = Scope {
        holes: &[],
        parameters: &parameters,
        locals: &locals,
    };
    let Some(body) = function.field(SynField::Body) else {
        return;
    };
    let final_return = final_return(body);
    for (statement, expression) in site_expressions(body) {
        let tree = norm(expression, &scope);
        if size(&tree) > TREE_NODES * 4 {
            continue;
        }
        let mut names = BTreeSet::new();
        names_of(&tree, &mut names);
        let whole = (module_level && final_return.as_ref() == Some(&statement.range()))
            .then(|| owner.to_owned());
        sites.push(Site {
            line: statement.line(),
            owner: owner.to_owned(),
            return_of: whole,
            tree,
            names,
        });
    }
}

/// The byte range of the final statement of `body` when it is a `return`.
fn final_return(body: PyNode<'_>) -> Option<std::ops::Range<usize>> {
    statements(body)
        .last()
        .filter(|s| s.kind() == SynKind::ReturnStatement)
        .map(|s| s.range())
}

/// Every return value, assignment value and bare expression under `at`, with its statement,
/// outside nested functions and classes.
fn site_expressions(at: PyNode<'_>) -> Vec<(PyNode<'_>, PyNode<'_>)> {
    let mut out = Vec::new();
    for child in at.named_children() {
        let expression = match child.kind() {
            SynKind::FunctionDefinition
            | SynKind::ClassDefinition
            | SynKind::DecoratedDefinition => continue,
            SynKind::ReturnStatement => child.named_children().next(),
            SynKind::ExpressionStatement => child.named_children().next().and_then(|e| {
                if e.kind() == SynKind::Assignment {
                    e.field(SynField::Right)
                } else {
                    Some(e)
                }
            }),
            _ => None,
        };
        match expression {
            Some(expression) => out.push((child, expression)),
            None => out.extend(site_expressions(child)),
        }
    }
    out
}

fn definitions(block: PyNode<'_>) -> Vec<PyNode<'_>> {
    block
        .named_children()
        .filter_map(|n| match n.kind() {
            SynKind::DecoratedDefinition => n.field(SynField::Definition),
            _ => Some(n),
        })
        .filter(|n| {
            matches!(
                n.kind(),
                SynKind::FunctionDefinition | SynKind::ClassDefinition
            )
        })
        .collect()
}

/// The formula of each public function at the top of the module that has one.
pub fn exported_expressions(root: PyNode<'_>) -> Vec<Formula> {
    definitions(root)
        .into_iter()
        .filter(|definition| definition.kind() == SynKind::FunctionDefinition)
        .filter_map(formula_of)
        .collect()
}

/// The formulas and sites of one parsed Python file.
pub fn file_expressions(root: PyNode<'_>) -> FileExpressions {
    let mut out = FileExpressions {
        formulas: exported_expressions(root),
        ..FileExpressions::default()
    };
    for definition in definitions(root) {
        let Some(name) = definition
            .field(SynField::Name)
            .map(|n| n.text().to_owned())
        else {
            continue;
        };
        if definition.kind() == SynKind::FunctionDefinition {
            collect_sites(definition, &name, true, &mut out.sites);
            out.contexts.insert(name, context_of(definition));
        } else if let Some(body) = definition.field(SynField::Body) {
            for method in definitions(body)
                .into_iter()
                .filter(|m| m.kind() == SynKind::FunctionDefinition)
            {
                let Some(method_name) = method.field(SynField::Name).map(|n| n.text().to_owned())
                else {
                    continue;
                };
                let owner = format!("{name}.{method_name}");
                collect_sites(method, &owner, false, &mut out.sites);
                out.contexts.insert(owner, context_of(method));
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

fn template_of(formula: &Formula) -> Tree {
    if formula.operator_only {
        anchored(&formula.tree, &formula.parameters)
    } else {
        formula.tree.clone()
    }
}

/// What a site shares with a formula, which decides what the formula's holes may bind there.
#[derive(Debug, Clone, Copy)]
struct Trust {
    /// The site is the whole return of another formula function in the formula's subpackage.
    wraps: bool,
    /// Holes may bind compound expressions such as `volatility * volatility * maturity`
    /// (dynd/xpd#128).
    compound: bool,
}

impl Trust {
    /// `whole_return` says whether the match is the whole final return of a formula function.
    /// Compound bindings need the formula's subpackage and a word that the site function's name
    /// or docstring shares with the formula function's name or docstring, or, when the site
    /// wraps the formula from its own module, with its parameter names.
    fn of(
        candidate: &Candidate<'_>,
        site_module: &str,
        site_context: Option<&BTreeSet<String>>,
        whole_return: bool,
    ) -> Self {
        let near = subpackage_of(candidate.module) == subpackage_of(site_module);
        let wraps = whole_return && near;
        let formula = candidate.formula;
        let shares = site_context.is_some_and(|site| {
            !site.is_disjoint(&formula.context)
                || (wraps
                    && candidate.module == site_module
                    && formula
                        .parameters
                        .iter()
                        .flat_map(|p| words(&p.name))
                        .any(|word| site.contains(&word)))
        });
        Self {
            wraps,
            compound: near && shares,
        }
    }

    /// Whether every hole binds an expression this trust allows, and no two holes bind one.
    fn accepts(self, binds: &[Option<&Tree>]) -> bool {
        binds.iter().flatten().all(|bound| self.binds(bound)) && binds_distinct(binds)
    }

    /// Whether a hole may bind this subtree: a name, attribute, subscript or literal always, a
    /// call when the site wraps the formula, and any other expression with compound trust
    /// except the sign or reciprocal that normalization makes of a name.
    fn binds(self, bound: &Tree) -> bool {
        match bound {
            Tree::Leaf(_) => true,
            Tree::Node { kind, .. } => match kind.as_str() {
                "attribute" | "subscript" | "integer" | "float" | "string" | "true" | "false" => {
                    true
                }
                "call" => self.wraps || self.compound,
                "neg" | "inv" => false,
                _ => self.compound,
            },
            Tree::Hole(_) => false,
        }
    }
}

/// Reports sites of `files` that recompute a formula of any file in the same top-level
/// package, and pairs of formula functions that compute the same thing, unless
/// `allowed_duplicates` lists the pair. Within one function, a formula contained in another
/// reported formula is left out. Each input is a file's shown path, its dotted module name,
/// and its expressions.
pub fn inline_expressions(
    files: &[(&str, Option<&str>, &FileExpressions)],
    allowed_duplicates: &[&BTreeSet<String>],
) -> Vec<InlineExpression> {
    let mut candidates: Vec<Candidate<'_>> = Vec::new();
    for &(path, module, expressions) in files {
        let Some(module) = module else {
            continue;
        };
        for formula in &expressions.formulas {
            candidates.push(Candidate {
                path,
                module,
                formula,
                template: template_of(formula),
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
                    || x.formula.operator_only
                    || !is_distinctive(x, y.module)
                    || crate::lookalikes::pair_is_allowed_duplicate(
                        (x.path, None, &x.formula.name),
                        (y.path, None, &y.formula.name),
                        allowed_duplicates,
                    )
                {
                    continue;
                }
                found.push(InlineExpression {
                    places: vec![
                        (x.path.to_owned(), x.formula.line),
                        (y.path.to_owned(), y.formula.line),
                    ],
                    formula: x.formula.name.clone(),
                    formula_path: None,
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
            let context = expressions.contexts.get(&site.owner);
            for (at, candidate) in candidates.iter().enumerate() {
                let formula = candidate.formula;
                if package_of(candidate.module) != package_of(module)
                    || (candidate.module == module && site.owner == formula.name)
                    || !is_distinctive(candidate, module)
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
                let trust = Trust::of(
                    candidate,
                    module,
                    context,
                    whole && root && owner_formula.is_some(),
                );
                if !trust.accepts(&binds) {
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
                        formula_path: Some(candidate.path.to_owned()),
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

fn unify_whole(candidate: &Candidate<'_>, matched: &Tree) -> bool {
    let mut binds = vec![None; candidate.formula.parameters.len()];
    unify(&candidate.template, matched, &mut binds)
}

/// The module-level function or method of a module-level class whose body holds `line`, with
/// its owner name and whether it is module-level.
fn function_at(root: PyNode<'_>, line: usize) -> Option<(PyNode<'_>, String, bool)> {
    let holds = |n: PyNode<'_>| (n.line()..=n.end_line()).contains(&line);
    let definition = definitions(root).into_iter().find(|d| holds(*d))?;
    let name = definition.field(SynField::Name)?.text().to_owned();
    if definition.kind() == SynKind::FunctionDefinition {
        return Some((definition, name, true));
    }
    let body = definition.field(SynField::Body)?;
    definitions(body)
        .into_iter()
        .filter(|m| m.kind() == SynKind::FunctionDefinition && holds(*m))
        .find_map(|m| {
            let method = m.field(SynField::Name)?.text().to_owned();
            Some((m, format!("{name}.{method}"), false))
        })
}

/// A term of a re-rendered sum or product, in parentheses unless it binds tighter.
fn term_text(term: &Tree, chain: &str) -> String {
    let text = render(term);
    let tight = match term {
        Tree::Leaf(_) => true,
        Tree::Node { kind, .. } => {
            matches!(
                kind.as_str(),
                "call" | "reduce" | "attribute" | "subscript" | "integer" | "float" | "string"
            ) || (is_unordered(kind) && kind != SUM && kind != PRODUCT)
                || (chain == SUM && kind == PRODUCT)
        }
        Tree::Hole(_) => false,
    };
    if tight { text } else { format!("({text})") }
}

/// `call` followed by the site terms the formula did not cover, each with its sign or side.
fn chain_text(call: String, chain: &str, rest: &[&Tree]) -> String {
    let (inverse, plus, minus) = if chain == SUM {
        ("neg", " + ", " - ")
    } else {
        ("inv", " * ", " / ")
    };
    let mut text = call;
    for term in rest {
        match term {
            Tree::Node { kind, children, .. } if kind == inverse && children.len() == 1 => {
                text.push_str(minus);
                text.push_str(&term_text(&children[0], chain));
            }
            _ => {
                text.push_str(plus);
                text.push_str(&term_text(term, chain));
            }
        }
    }
    text
}

/// One syntax node of a site function, normalized with and without its locals substituted.
struct Spelled<'a> {
    tree: &'a Tree,
    plain: &'a Tree,
    locals: &'a HashMap<String, Tree>,
    /// The node's source text and the names it reads.
    text: &'a str,
    names: &'a BTreeSet<String>,
}

impl Spelled<'_> {
    /// `bound` as the site spells it: the name of a local whose value it is, or its own text
    /// when the node already holds that text. `None` for an expression that only a substituted
    /// local computes, which the call would compute a second time.
    fn bound(&self, bound: &Tree) -> Option<Tree> {
        let mut names: Vec<&String> = self
            .locals
            .iter()
            .filter(|(_, value)| *value == bound)
            .map(|(name, _)| name)
            .collect();
        names.sort();
        if let Some(name) = names.first() {
            return Some(Tree::Leaf((*name).clone()));
        }
        let spelled = match bound {
            Tree::Leaf(text) if text.starts_with(|c: char| c.is_alphabetic() || c == '_') => {
                self.names.contains(text)
            }
            _ => self.text.contains(&render(bound)),
        };
        spelled.then(|| bound.clone())
    }

    /// The call with every bound hole spelled as the site spells it.
    fn call(&self, candidate: &Candidate<'_>, binds: &[Option<&Tree>]) -> Option<String> {
        let spelled: Vec<Option<Tree>> = binds
            .iter()
            .map(|bound| match bound {
                Some(tree) => self.bound(tree).map(Some),
                None => Some(None),
            })
            .collect::<Option<_>>()?;
        let binds: Vec<Option<&Tree>> = spelled.iter().map(Option::as_ref).collect();
        call_text(candidate, &binds)
    }
}

/// The replacement text when `template` matches a site node as a whole, or as a sub-multiset
/// of a sum or product whose other terms re-render around the call, and whether it is such a
/// longer chain. The other terms re-render from the node's own text, so a chain that a
/// substituted local widened is refused. `None` also when `trust` refuses a binding.
fn replacement(
    candidate: &Candidate<'_>,
    site: &Spelled<'_>,
    trust: Trust,
) -> Option<(String, bool)> {
    let holes = candidate.formula.parameters.len();
    let mut binds = vec![None; holes];
    if unify(&candidate.template, site.tree, &mut binds) {
        return trust
            .accepts(&binds)
            .then(|| site.call(candidate, &binds))
            .flatten()
            .map(|call| (call, false));
    }
    let (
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
        Tree::Node {
            kind: pk,
            children: pc,
            ..
        },
    ) = (&candidate.template, site.tree, site.plain)
    else {
        return None;
    };
    if tk != sk
        || pk != sk
        || pc.len() != sc.len()
        || !(tk == SUM || tk == PRODUCT)
        || tc.len() >= sc.len()
        || sc.len() > CHAIN_TERMS
    {
        return None;
    }
    let mut binds = vec![None; holes];
    let mut used = vec![false; sc.len()];
    if !embed_trees(tc, sc, &mut binds, &mut used) || !trust.accepts(&binds) {
        return None;
    }
    let call = site.call(candidate, &binds)?;
    let rest: Vec<&Tree> = pc
        .iter()
        .zip(&used)
        .filter(|(_, used)| !**used)
        .map(|(term, _)| term)
        .collect();
    Some((chain_text(call, tk, &rest), true))
}

/// Whether every variable `text` reads means at `before` what it meant where the site function
/// first computed it: a name the function never binds, or a local other than a parameter that
/// it binds once in a top-level statement ending before `before`.
fn reads_settled_names(
    text: &str,
    function: PyNode<'_>,
    (counts, parameters): (&HashMap<String, usize>, &[String]),
    before: usize,
) -> bool {
    let view = SyntaxView::parse(text);
    let Some(body) = function.field(SynField::Body) else {
        return false;
    };
    let assigned_before = |name: &str| {
        statements(body).iter().any(|statement| {
            statement.range().end <= before
                && assignment(*statement)
                    .and_then(|a| a.field(SynField::Left))
                    .is_some_and(|left| {
                        left.dfs()
                            .any(|n| n.kind() == SynKind::Identifier && n.text() == name)
                    })
        })
    };
    view.error_count() == 0
        && view
            .root(text)
            .dfs()
            .filter(|n| n.kind() == SynKind::Identifier && is_variable(*n))
            .all(|n| match counts.get(n.text()) {
                None => true,
                Some(1) => !parameters.iter().any(|p| *p == n.text()) && assigned_before(n.text()),
                Some(_) => false,
            })
}

/// The byte range and replacement text of the inline copy of `formula` reported on `line` of
/// `site_root`, with `formula` read from `formula_root` (dynd/xpd#129). Each root comes with
/// its dotted module name. The replacement is the suggested call, followed by the terms of a
/// longer sum or product that the formula does not cover. A coercion stays around the call,
/// `.item()` goes with the copy it ends, and a local's bare name is left to its assignment,
/// which is the copy. `None` when no copy starts on `line`, the statement holds a comment, a
/// binding is not trusted or only a substituted local computes it, a local widened the chain,
/// or the call would read a name that the site function rebinds or binds only later.
pub fn inline_expression_edit(
    (site_root, site_module): (PyNode<'_>, &str),
    line: usize,
    (formula_root, formula_module): (PyNode<'_>, &str),
    formula: &str,
) -> Option<(Range<usize>, String)> {
    let formula = definitions(formula_root)
        .into_iter()
        .filter(|d| d.kind() == SynKind::FunctionDefinition)
        .find(|d| d.field(SynField::Name).is_some_and(|n| n.text() == formula))
        .and_then(|d| formula_of(d))?;
    let candidate = Candidate {
        path: "",
        module: formula_module,
        template: template_of(&formula),
        formula: &formula,
    };
    if !is_distinctive(&candidate, site_module) {
        return None;
    }
    let (function, owner, module_level) = function_at(site_root, line)?;
    if site_module == formula_module && owner == formula.name {
        return None;
    }
    let context = context_of(function);
    let parameters = parameter_names(function);
    let locals = locals_of(function, &[], &parameters);
    let scope = Scope {
        holes: &[],
        parameters: &parameters,
        locals: &locals,
    };
    let unfolded = HashMap::new();
    let plain_scope = Scope {
        holes: &[],
        parameters: &parameters,
        locals: &unfolded,
    };
    let body = function.field(SynField::Body)?;
    let final_return = final_return(body);
    let counts = binding_counts(function);
    let owner_is_formula = module_level && formula_of(function).is_some();
    if counts.contains_key(&formula.name) || parameters.contains(&formula.name) {
        return None;
    }
    site_expressions(body)
        .into_iter()
        .filter(|(statement, _)| statement.line() == line)
        .filter(|(statement, _)| !statement.dfs().any(|n| n.kind() == SynKind::Comment))
        .find_map(|(statement, expression)| {
            let root_tree = norm(expression, &scope);
            let whole_return =
                owner_is_formula && final_return.as_ref() == Some(&statement.range());
            expression.dfs().find_map(|at| {
                let item = at
                    .field(SynField::Function)
                    .and_then(|f| f.field(SynField::Attribute))
                    .is_some_and(|a| a.text() == "item");
                if matches!(
                    at.kind(),
                    SynKind::ParenthesizedExpression | SynKind::Identifier
                ) || (!item && stripped(at, &scope).is_some())
                {
                    return None;
                }
                let tree = norm(at, &scope);
                let plain = norm(at, &plain_scope);
                let root = tree == root_tree;
                let whole = unify_whole(&candidate, &tree);
                let trust = Trust::of(
                    &candidate,
                    site_module,
                    Some(&context),
                    whole && root && whole_return,
                );
                let names: BTreeSet<String> = at
                    .dfs()
                    .filter(|n| n.kind() == SynKind::Identifier && is_variable(*n))
                    .map(|n| n.text().to_owned())
                    .collect();
                let spelled = Spelled {
                    tree: &tree,
                    plain: &plain,
                    locals: &locals,
                    text: at.text(),
                    names: &names,
                };
                let (mut text, chain) = replacement(&candidate, &spelled, trust)?;
                if !reads_settled_names(
                    &text,
                    function,
                    (&counts, &parameters),
                    statement.range().start,
                ) {
                    return None;
                }
                let loose = at.parent().is_some_and(|p| {
                    !matches!(
                        p.kind(),
                        SynKind::ParenthesizedExpression
                            | SynKind::ArgumentList
                            | SynKind::KeywordArgument
                            | SynKind::List
                            | SynKind::Tuple
                            | SynKind::ExpressionList
                            | SynKind::ReturnStatement
                            | SynKind::Assignment
                            | SynKind::ExpressionStatement
                    )
                });
                if chain && loose {
                    text = format!("({text})");
                }
                Some((at.range(), text))
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::tests::on;
    use xpd_python::SyntaxView;

    /// Formulas shaped like the scikit-com sites of dynd/xpd#119: coercions, guards and locals
    /// before the return, a tuple unpack of `np.broadcast_arrays`, and an operator-only formula.
    const FORMULAS: &str = r#"import numpy as np


def capture_price(price, generation):
    """Doc."""
    p = np.asarray(price, dtype=np.float64)
    q = np.asarray(generation, dtype=np.float64)
    total_q = np.sum(q).item()
    if total_q <= 0.0:
        return 0.0
    return (np.vdot(p, q) / total_q).item()


def minram_sfd(ram_sfd, r_amr, f_max_sfd):
    return np.maximum(
        np.asarray(ram_sfd, dtype=np.float64),
        r_amr * np.asarray(f_max_sfd, dtype=np.float64),
    )


def residual_load(load, wind, solar):
    demand, wind_arr, solar_arr = np.broadcast_arrays(
        finite_float_array(load, "load"),
        finite_float_array(wind, "wind"),
        finite_float_array(solar, "solar"),
    )
    return demand - wind_arr - solar_arr


def lp_equality_constraint(a_eq, x, b_eq):
    aex = np.asarray(a_eq @ x, dtype=np.float64)
    return aex - b_eq


def black76_call(forward, strike, volatility, rate, maturity):
    """Discounted futures call option under lognormal dynamics."""
    return lognormal_option(
        forward,
        strike,
        volatility * volatility * maturity,
        "call",
        discount=np.exp(-rate * maturity),
    )


def spot_proxy(average_forward, seasonal_premium):
    """Implied spot proxy."""
    fbar = np.asarray(average_forward, dtype=np.float64)
    prem = np.asarray(seasonal_premium, dtype=np.float64)
    return np.asarray(fbar * np.exp(prem), dtype=np.float64)
"#;

    /// One row: a label, the module of the second file (`pkg.formulas` appends the code to the
    /// formulas file), its code, and a text the finding there contains, or `None` when the rule
    /// stays quiet on that file.
    type Row = (
        &'static str,
        &'static str,
        &'static str,
        Option<&'static str>,
    );

    /// A site recomputes a formula when it equals it, or contains all terms of its sum or product,
    /// after coercions, `.item()`, validators and once-assigned locals unfold, reductions meet their
    /// method form, and sums, products and `np.maximum` arguments reorder (dynd/xpd#119). Two
    /// formula functions with the same formula are one pair when the formula names enough distinct
    /// operations for their distance. A pair naming one operation, any operator-only pair, another
    /// package, a two-operation formula from another subpackage, two parameters bound to one
    /// expression, another reduction, an operator-only formula under other names, plain clones,
    /// one-named-operation formulas even when wrapped as a whole return (dynd/xpd#132), and a
    /// function's own body stay quiet. A hole binds a compound expression only in the formula's
    /// subpackage, when the site function shares a name or docstring word with the formula
    /// function, or with its parameter names when the site is the whole return of a formula
    /// function in the same module, and never a sign flip that normalization makes
    /// (dynd/xpd#128).
    const ROWS: &[Row] = &[
        (
            "compound forward with a shared name word (black_scholes_call)",
            "pkg.user",
            "def black_scholes_call(spot, volatility, strike, rate, maturity):\n    \"\"\"Black-Scholes call on a geometric Brownian motion.\"\"\"\n    forward = spot * np.exp(rate * maturity)\n    value = lognormal_option(\n        forward, strike, volatility * volatility * maturity, \"call\", discount=np.exp(-rate * maturity)\n    )\n    return np.asarray(value, dtype=np.float64)\n",
            Some(
                "Call `black76_call(spot * np.exp(rate * maturity), strike, volatility, rate, maturity)`",
            ),
        ),
        (
            "compound forward without a shared word",
            "pkg.user",
            "def premium(spot, volatility, strike, rate, maturity):\n    forward = spot * np.exp(rate * maturity)\n    return lognormal_option(\n        forward, strike, volatility * volatility * maturity, \"call\", discount=np.exp(-rate * maturity)\n    )\n",
            None,
        ),
        (
            "one-named-op formula in whole return of a same-module formula (cost_of_carry_forward)",
            "pkg.formulas",
            "\n\ndef cost_of_carry_forward(spot, rate, convenience_yield, maturity):\n    \"\"\"Cost-of-carry forward.\"\"\"\n    s = np.asarray(spot, dtype=np.float64)\n    r = np.asarray(rate, dtype=np.float64)\n    y = np.asarray(convenience_yield, dtype=np.float64)\n    tau = np.asarray(maturity, dtype=np.float64)\n    return np.asarray(s * np.exp((r - y) * tau), dtype=np.float64)\n",
            None,
        ),
        (
            "sign flip that normalization makes of a name",
            "pkg.formulas",
            "\n\ndef spot_discount(spot, seasonal_premium):\n    \"\"\"Spot proxy discount.\"\"\"\n    return spot * np.exp(-seasonal_premium)\n",
            None,
        ),
        (
            "compound premium in the whole return of a formula in another module",
            "pkg.user",
            "def cost_of_carry_forward(spot, rate, convenience_yield, maturity):\n    \"\"\"Cost-of-carry forward.\"\"\"\n    s = np.asarray(spot, dtype=np.float64)\n    r = np.asarray(rate, dtype=np.float64)\n    y = np.asarray(convenience_yield, dtype=np.float64)\n    tau = np.asarray(maturity, dtype=np.float64)\n    return np.asarray(s * np.exp((r - y) * tau), dtype=np.float64)\n",
            None,
        ),
        (
            "capture price inside a longer quotient (value_factor)",
            "pkg.user",
            "def value_factor(prices, generation, *, zero_tol=1e-12):\n    p_arr = np.asarray(prices, dtype=np.float64)\n    g_arr = np.asarray(generation, dtype=np.float64)\n    total_gen = np.sum(g_arr).item()\n    mean_price = np.mean(p_arr).item()\n    if total_gen <= 0.0:\n        raise ValueError\n    capture = np.vdot(p_arr, g_arr).item() / total_gen\n    return capture / mean_price\n",
            Some("Call `capture_price(prices, generation)`"),
        ),
        (
            "method-form reduction and validators (capture_ratio)",
            "pkg.user",
            "def capture_ratio(prices, generation):\n    price = finite_float_array(prices, \"prices\")\n    gen = finite_float_array(generation, \"generation\")\n    total_gen = float(gen.sum())\n    capture = np.vdot(price, gen) / total_gen\n    return (capture / price.mean(), True)\n",
            Some("Call `capture_price(prices, generation)`"),
        ),
        (
            "one-named-op commuted maximum around another call (ram_with_minram)",
            "pkg.user",
            "def ram_with_minram(f_max, frm, fav, f_ref, min_ram):\n    fm = np.asarray(f_max, dtype=np.float64)\n    return np.maximum(min_ram * fm, ram_from_reference(fm, frm, fav, f_ref))\n",
            None,
        ),
        (
            "operator-only formula with the same names (residual_load_error)",
            "pkg.user",
            "def residual_load_error(load, wind, solar, forecast_residual):\n    return np.asarray(\n        np.asarray(load, dtype=np.float64)\n        - np.asarray(wind, dtype=np.float64)\n        - np.asarray(solar, dtype=np.float64)\n        - np.asarray(forecast_residual, dtype=np.float64),\n        dtype=np.float64,\n    )\n",
            Some("`residual_load` from `pkg.formulas` as part of a longer sum or product"),
        ),
        (
            "operator-only pair in one module (lp_constraint_slack)",
            "pkg.formulas",
            "\n\ndef lp_constraint_slack(a_mat, x, b_vec):\n    return a_mat @ x - b_vec\n",
            None,
        ),
        (
            "operator-only mirrored stationarity residuals in one module",
            "pkg.user",
            "def generator_stationarity_residual(price, variable_cost, mu_lower, mu_upper):\n    return price - variable_cost + mu_lower - mu_upper\n\n\ndef demand_stationarity_residual(marginal_utility, price, mu_lower, mu_upper):\n    return marginal_utility - price + mu_lower - mu_upper\n",
            None,
        ),
        (
            "operator-only affine pair in one module",
            "pkg.user",
            "def scale_shift_covariance(sigma, a, b):\n    return a * sigma + b\n\n\ndef linear_trend(t, a0, a1):\n    return a0 + a1 * t\n",
            None,
        ),
        (
            "two-named-op pair across coercions (weighted_avg_price)",
            "pkg.formulas",
            "\n\ndef weighted_avg_price(prices, weights):\n    return np.vdot(prices, weights) / np.sum(weights)\n",
            Some("`capture_price` in `pkg.formulas` and `weighted_avg_price`"),
        ),
        (
            "pair with one named operation",
            "pkg.user",
            "def dot_return(scale, sigmas, dw):\n    return float(scale * np.vdot(sigmas, dw))\n\n\ndef dot_item(scale, sigmas, dw):\n    return scale * np.vdot(sigmas, dw).item()\n",
            None,
        ),
        (
            "operator-only formula under other names",
            "pkg.user",
            "def spread(a, b, c, d):\n    return a - b - c - d\n",
            None,
        ),
        (
            "operator-only pair across modules",
            "pkg.user",
            "def slack(a_mat, x, b_vec):\n    return a_mat @ x - b_vec\n",
            None,
        ),
        (
            "another top-level package",
            "other.user",
            "def ratio(prices, generation):\n    return np.vdot(prices, generation) / np.sum(generation) / np.mean(prices)\n",
            None,
        ),
        (
            "two-operation formula from another subpackage",
            "pkg.sub.user",
            "def ratio(prices, generation):\n    return np.vdot(prices, generation) / np.sum(generation) / np.mean(prices)\n",
            None,
        ),
        (
            "two parameters bound to one name",
            "pkg.user",
            "def self_weighted(x):\n    return np.vdot(x, x) / np.sum(x)\n",
            None,
        ),
        (
            "another reduction",
            "pkg.user",
            "def ratio(prices, generation):\n    return np.vdot(prices, generation) / np.mean(generation)\n",
            None,
        ),
        (
            "plain alpha-renamed clones left to duplicate-definition",
            "pkg.user",
            "def scaled_gap(a, b, c):\n    return np.exp(a) * (b - c)\n\n\ndef scaled_diff(x, y, z):\n    return np.exp(x) * (y - z)\n",
            None,
        ),
        (
            "one-operation formula",
            "pkg.user",
            "def project(x, y):\n    return np.dot(x, y)\n\n\ndef g(x, y):\n    return np.dot(x, y)[0]\n",
            None,
        ),
        (
            "own body",
            "pkg.user",
            "def total_cost(price, qty):\n    cost = np.sum(price * qty)\n    return cost * 1.2\n",
            None,
        ),
    ];

    #[test]
    fn inline_exported_expression_boundary_table() {
        let base_formulas = on(FORMULAS, file_expressions);
        let empty_site = on("", file_expressions);
        for &(label, module, code, expected) in ROWS {
            let combined;
            let parsed_site;
            let (site_path, formulas, site) = if module == "pkg.formulas" {
                combined = on(&format!("{FORMULAS}{code}"), file_expressions);
                ("pkg/formulas.py", &combined, &empty_site)
            } else {
                let site_path = match module {
                    "pkg.user" => "pkg/user.py",
                    "pkg.sub.user" => "pkg/sub/user.py",
                    _ => "other/user.py",
                };
                parsed_site = on(&format!("import numpy as np\n\n\n{code}"), file_expressions);
                (site_path, &base_formulas, &parsed_site)
            };
            let files = [
                ("pkg/formulas.py", Some("pkg.formulas"), formulas),
                (site_path, Some(module), site),
            ];
            let found: Vec<String> = inline_expressions(&files, &[])
                .into_iter()
                .filter(|f| f.places.iter().any(|(path, _)| path == site_path))
                .map(|f| f.message)
                .collect();
            match expected {
                Some(text) => assert!(
                    found.len() == 1 && found[0].contains(text),
                    "{label}: {found:?}"
                ),
                None => assert!(found.is_empty(), "{label}: {found:?}"),
            }
        }
    }

    /// One row: a label, the `allowed-duplicates` names listed together, and whether the
    /// `capture_price`/`weighted_avg_price` pair is still reported.
    type AllowedRow = (&'static str, &'static [&'static str], bool);

    /// Pairs honor `[tool.xpd] allowed-duplicates` like `duplicate-definition` and stay reported by
    /// default (dynd/xpd#129).
    const ALLOWED_ROWS: &[AllowedRow] = &[
        ("no entry", &[], true),
        (
            "both functions in one entry",
            &["capture_price", "weighted_avg_price"],
            false,
        ),
        (
            "module-qualified names",
            &[
                "pkg.formulas:capture_price",
                "pkg.formulas:weighted_avg_price",
            ],
            false,
        ),
        (
            "one function with another name",
            &["capture_price", "residual_load"],
            true,
        ),
    ];

    #[test]
    fn inline_exported_expression_allowed_duplicates_table() {
        let code = format!(
            "{FORMULAS}\n\ndef weighted_avg_price(prices, weights):\n    return np.vdot(prices, weights) / np.sum(weights)\n"
        );
        let expressions = on(&code, file_expressions);
        let files = [("pkg/formulas.py", Some("pkg.formulas"), &expressions)];
        for &(label, names, reported) in ALLOWED_ROWS {
            let group: BTreeSet<String> = names.iter().map(|&name| name.to_owned()).collect();
            let groups = [&group];
            let allowed = if names.is_empty() {
                &[][..]
            } else {
                &groups[..]
            };
            let pairs = inline_expressions(&files, allowed)
                .into_iter()
                .filter(|f| f.places.len() == 2)
                .count();
            assert_eq!(pairs, usize::from(reported), "{label}");
        }
    }

    /// One row: a label, the code of a site module in `pkg`, the 1-based line of the reported
    /// site, the formula, and that line once `inline_expression_edit` rewrites it, or `None` when
    /// it leaves the site alone.
    type EditRow = (
        &'static str,
        &'static str,
        usize,
        &'static str,
        Option<&'static str>,
    );

    /// The executable fix writes the suggested call over the matched expression, spells a binding
    /// by the local that holds it, keeps the other terms of a longer sum or product, parenthesizes
    /// them inside a looser operator, keeps a coercion around the call and drops the `.item()` of
    /// the copy (dynd/xpd#129). A statement holding a comment, a chain a local widened, a binding
    /// only a substituted local computes, a call that would read a name the function rebinds, a site function that binds the formula's name, an
    /// untrusted compound binding, and a line without a copy get no edit.
    const EDIT_ROWS: &[EditRow] = &[
        (
            "whole copy through a local",
            "def f(prices, gen):\n    capture = np.vdot(prices, gen) / np.sum(gen)\n    return capture\n",
            2,
            "capture_price",
            Some("    capture = capture_price(prices, gen)"),
        ),
        (
            "bindings spelled by their locals",
            "def f(prices, gen):\n    p = np.asarray(prices, dtype=np.float64)\n    w = gen[1:]\n    return np.vdot(p, w) / np.sum(w)\n",
            4,
            "capture_price",
            Some("    return capture_price(p, w)"),
        ),
        (
            "coercion kept and item dropped",
            "def f(prices, gen):\n    a = float(np.vdot(prices, gen) / np.sum(gen))\n    return a + (np.vdot(gen, prices) / np.sum(prices)).item()\n",
            3,
            "capture_price",
            Some("    return a + capture_price(gen, prices)"),
        ),
        (
            "coercion kept around a whole copy",
            "def f(prices, gen):\n    return float(np.vdot(prices, gen) / np.sum(gen))\n",
            2,
            "capture_price",
            Some("    return float(capture_price(prices, gen))"),
        ),
        (
            "longer quotient keeps the other divisor",
            "def f(prices, gen, mean_price):\n    return np.vdot(prices, gen) / np.sum(gen) / mean_price\n",
            2,
            "capture_price",
            Some("    return capture_price(prices, gen) / mean_price"),
        ),
        (
            "longer product inside a sum",
            "def f(x, p, g, w):\n    return x + np.vdot(p, g) / np.sum(g) * w\n",
            2,
            "capture_price",
            Some("    return x + (capture_price(p, g) * w)"),
        ),
        (
            "longer sum keeps the other signed terms",
            "def f(load, wind, solar, other):\n    return load - wind - other - solar\n",
            2,
            "residual_load",
            Some("    return residual_load(load, wind, solar) - other"),
        ),
        (
            "binding only a substituted local computes",
            "def spot_scale(x, a, b):\n    e = np.exp(a + b)\n    return x * e\n",
            3,
            "spot_proxy",
            None,
        ),
        (
            "one-named-op formula stays untouched even when compound binding is spelled",
            "def spot_scale(x, a, b):\n    return x * np.exp(a + b)\n",
            2,
            "spot_proxy",
            None,
        ),
        (
            "longer product widened by a local",
            "def f(prices, gen, a, b):\n    scale = a * b\n    return scale * np.vdot(prices, gen) / np.sum(gen)\n",
            3,
            "capture_price",
            None,
        ),
        (
            "compound binding with a shared word",
            "def black_scholes_call(spot, volatility, strike, rate, maturity):\n    value = lognormal_option(spot * np.exp(rate * maturity), strike, volatility * volatility * maturity, \"call\", discount=np.exp(-rate * maturity))\n    return value\n",
            2,
            "black76_call",
            Some(
                "    value = black76_call(spot * np.exp(rate * maturity), strike, volatility, rate, maturity)",
            ),
        ),
        (
            "compound binding without a shared word",
            "def premium(spot, volatility, strike, rate, maturity):\n    value = lognormal_option(spot * np.exp(rate * maturity), strike, volatility * volatility * maturity, \"call\", discount=np.exp(-rate * maturity))\n    return value\n",
            2,
            "black76_call",
            None,
        ),
        (
            "comment inside the statement",
            "def f(prices, gen):\n    capture = (\n        np.vdot(prices, gen)  # revenue\n        / np.sum(gen)\n    )\n    return capture\n",
            2,
            "capture_price",
            None,
        ),
        (
            "input rebound in a loop",
            "def f(p, g):\n    total = np.sum(g)\n    for _ in range(2):\n        g = g * 2\n    return np.vdot(p, g) / total\n",
            5,
            "capture_price",
            None,
        ),
        (
            "parameter rebound before the copy",
            "def f(volume, quantities):\n    volume = min(volume, 3.0)\n    q = np.asarray(quantities)\n    before = np.cumulative_sum(q, include_initial=True)[:-1]\n    return np.vdot(q, before) / np.sum(volume)\n",
            5,
            "capture_price",
            None,
        ),
        (
            "site function binds the formula's name",
            "def f(prices, gen, capture_price):\n    return np.vdot(prices, gen) / np.sum(gen)\n",
            2,
            "capture_price",
            None,
        ),
        (
            "other line",
            "def f(prices, gen):\n    capture = np.vdot(prices, gen) / np.sum(gen)\n    return capture\n",
            1,
            "capture_price",
            None,
        ),
    ];

    #[test]
    fn inline_expression_edit_boundary_table() {
        let formulas_view = SyntaxView::parse(FORMULAS);
        let formulas = formulas_view.root(FORMULAS);
        for &(label, code, line, formula, expected) in EDIT_ROWS {
            let source = format!("import numpy as np\n{code}");
            let view = SyntaxView::parse(&source);
            let edit = inline_expression_edit(
                (view.root(&source), "pkg.user"),
                line + 1,
                (formulas, "pkg.formulas"),
                formula,
            );
            let rewritten = edit.map(|(range, text)| {
                let mut out = source.clone();
                out.replace_range(range, &text);
                out.lines().nth(line).unwrap_or_default().to_owned()
            });
            assert_eq!(rewritten.as_deref(), expected, "{label}");
        }
    }
}
