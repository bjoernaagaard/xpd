//! `untangle/inline-project-helper`: boolean tests that spell out the body of a project's own
//! one-`return` predicate instead of calling it (dynd/xpd#113).
//!
//! A helper is a module-level function whose body, after its docstring, is one `return` of an
//! `and`/`or`/`not` combination with at least two operands. Its parameters become holes. Every
//! other `and`/`or`/`not` expression is normalized the same way: parentheses dropped, chains
//! flattened, `not` pushed inward with De Morgan and single comparison flips, and chain operands
//! compared as unordered multisets. A site matches when it equals the helper's form or its
//! negation, or when the helper's operands are a sub-multiset of one chain of the site.

use std::collections::BTreeMap;
use std::ops::Range;

use serde::{Deserialize, Serialize};

use xpd_python::{PyNode, SynField, SynKind};

/// The fewest `and`/`or` operands of a helper body.
const HELPER_OPERANDS: usize = 2;

/// One syntax tree with parameters replaced by holes. Each node keeps its source text so a
/// bound hole renders as the site wrote it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tree {
    Leaf(String),
    Node {
        kind: String,
        text: String,
        children: Vec<Self>,
    },
    Hole(usize),
}

/// The `and`/`or` connective of a chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Connective {
    And,
    Or,
}

impl Connective {
    fn flip(self) -> Self {
        match self {
            Self::And => Self::Or,
            Self::Or => Self::And,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Self::And => "and",
            Self::Or => "or",
        }
    }
}

/// A boolean expression in negation normal form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Form {
    Chain(Connective, Vec<Self>),
    Not(Tree),
    Atom(Tree),
}

/// A one-`return` predicate of one file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Helper {
    name: String,
    parameters: usize,
    form: Form,
}

/// One maximal `and`/`or`/`not` expression of one file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Site {
    line: usize,
    form: Form,
    /// The source text of each top-level chain operand, when the site is a chain.
    texts: Vec<String>,
    /// The enclosing one-`return` function, when the site is its whole return value.
    whole_return_of: Option<String>,
    /// The enclosing helper, whose own body is never reported.
    inside: Option<String>,
}

/// The helpers and sites of one file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileForms {
    helpers: Vec<Helper>,
    sites: Vec<Site>,
    /// The raise guards of each function, for `preferred-helpers` (dynd/xpd#121).
    #[serde(default)]
    pub validators: Vec<super::validators::Validator>,
}

impl FileForms {
    pub fn is_empty(&self) -> bool {
        self.helpers.is_empty() && self.sites.is_empty() && self.validators.is_empty()
    }
}

/// One inline copy of a helper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineCopy {
    pub path: String,
    pub line: usize,
    pub helper: String,
    /// The shown path of the file that defines the helper.
    pub helper_path: String,
    pub message: String,
}

fn is_chain(node: PyNode<'_>) -> bool {
    matches!(node.kind(), SynKind::BooleanOperator | SynKind::NotOperator)
}

pub fn unwrap_parens(node: PyNode<'_>) -> PyNode<'_> {
    let mut node = node;
    while node.kind() == SynKind::ParenthesizedExpression {
        let Some(inner) = node.named_children().find(|n| n.kind() != SynKind::Comment) else {
            break;
        };
        node = inner;
    }
    node
}

/// Whether an identifier is a plain variable reference, not an attribute or keyword name.
pub fn is_variable(node: PyNode<'_>) -> bool {
    let Some(parent) = node.parent() else {
        return true;
    };
    match parent.kind() {
        SynKind::Attribute => parent
            .field(SynField::Attribute)
            .is_none_or(|a| a.range() != node.range()),
        SynKind::KeywordArgument => parent
            .field(SynField::Name)
            .is_none_or(|n| n.range() != node.range()),
        _ => true,
    }
}

pub fn tree(node: PyNode<'_>, holes: &[String]) -> Tree {
    let node = unwrap_parens(node);
    if node.kind() == SynKind::Identifier && is_variable(node) {
        let text = node.text();
        if let Some(at) = holes.iter().position(|h| *h == text) {
            return Tree::Hole(at);
        }
        return Tree::Leaf(text.to_owned());
    }
    let children: Vec<Tree> = node
        .children()
        .filter(|c| c.kind() != SynKind::Comment && c.text() != ",")
        .map(|c| tree(c, holes))
        .collect();
    if children.is_empty() {
        return Tree::Leaf(node.text().to_owned());
    }
    Tree::Node {
        kind: node.kind().name().to_owned(),
        text: node.text().to_owned(),
        children,
    }
}

/// The comparison that negates `op`, for a comparison with one operator.
fn flipped(op: &str) -> Option<&'static str> {
    Some(match op {
        "<" => ">=",
        "<=" => ">",
        ">" => "<=",
        ">=" => "<",
        "==" => "!=",
        "!=" => "==",
        "in" => "not in",
        "not in" => "in",
        "is" => "is not",
        "is not" => "is",
        _ => return None,
    })
}

/// The atom for `node`, negated when `negate` is set and the node is a single comparison.
fn atom(node: PyNode<'_>, holes: &[String], negate: bool) -> Form {
    let node = unwrap_parens(node);
    if node.kind() == SynKind::ComparisonOperator {
        let operands: Vec<PyNode<'_>> = node.named_children().collect();
        let ops: Vec<String> = node
            .children()
            .filter(|c| !c.is_named())
            .map(|c| c.text().to_owned())
            .collect();
        if operands.len() == 2 && ops.len() == 1 {
            let op = ops[0].split_whitespace().collect::<Vec<_>>().join(" ");
            let op = if negate {
                match flipped(&op) {
                    Some(flip) => flip.to_owned(),
                    None => return Form::Not(tree(node, holes)),
                }
            } else {
                op
            };
            return Form::Atom(Tree::Node {
                kind: "comparison_operator".to_owned(),
                text: node.text().to_owned(),
                children: vec![
                    tree(operands[0], holes),
                    Tree::Leaf(op),
                    tree(operands[1], holes),
                ],
            });
        }
    }
    if negate {
        Form::Not(tree(node, holes))
    } else {
        Form::Atom(tree(node, holes))
    }
}

/// The negation normal form of `node`, negated when `negate` is set.
pub(super) fn form(node: PyNode<'_>, holes: &[String], negate: bool) -> Form {
    let node = unwrap_parens(node);
    match node.kind() {
        SynKind::NotOperator => match node.field(SynField::Argument) {
            Some(argument) => form(argument, holes, !negate),
            None => atom(node, holes, negate),
        },
        SynKind::BooleanOperator => {
            let word = node.field(SynField::Operator).map(|o| o.text().to_owned());
            let connective = match word.as_deref() {
                Some("and") => Connective::And,
                Some("or") => Connective::Or,
                _ => return atom(node, holes, negate),
            };
            let connective = if negate {
                connective.flip()
            } else {
                connective
            };
            let mut operands = Vec::new();
            for side in [SynField::Left, SynField::Right] {
                let Some(child) = node.field(side) else {
                    continue;
                };
                match form(child, holes, negate) {
                    Form::Chain(inner, parts) if inner == connective => operands.extend(parts),
                    other => operands.push(other),
                }
            }
            Form::Chain(connective, operands)
        }
        _ => atom(node, holes, negate),
    }
}

/// The top-level operands of a chain node and their source texts, flattening nested
/// parentheses with the same connective.
fn chain_operands<'t>(node: PyNode<'t>, word: &str, out: &mut Vec<PyNode<'t>>) {
    let node = unwrap_parens(node);
    let same = node.kind() == SynKind::BooleanOperator
        && node
            .field(SynField::Operator)
            .is_some_and(|o| o.text() == word);
    if same {
        for side in [SynField::Left, SynField::Right] {
            if let Some(child) = node.field(side) {
                chain_operands(child, word, out);
            }
        }
    } else {
        out.push(node);
    }
}

pub(super) fn parameter_names(function: PyNode<'_>) -> Vec<String> {
    let Some(list) = function.field(SynField::Parameters) else {
        return Vec::new();
    };
    list.named_children()
        .filter_map(|p| match p.kind() {
            SynKind::Identifier => Some(p.text().to_owned()),
            SynKind::TypedParameter => p
                .named_children()
                .find(|c| c.kind() == SynKind::Identifier)
                .map(|c| c.text().to_owned()),
            SynKind::DefaultParameter | SynKind::TypedDefaultParameter => {
                p.field(SynField::Name).map(|n| n.text().to_owned())
            }
            _ => None,
        })
        .collect()
}

/// The single returned expression of a function body, after an optional docstring.
fn single_return<'t>(function: PyNode<'t>) -> Option<PyNode<'t>> {
    let body = function.field(SynField::Body)?;
    let statements: Vec<PyNode<'t>> = body
        .named_children()
        .filter(|s| s.kind() != SynKind::Comment)
        .collect();
    let rest = match statements.as_slice() {
        [first, rest @ ..]
            if first.kind() == SynKind::ExpressionStatement
                && first
                    .named_children()
                    .next()
                    .is_some_and(|e| e.kind() == SynKind::String) =>
        {
            rest
        }
        all => all,
    };
    let [only] = rest else {
        return None;
    };
    if only.kind() != SynKind::ReturnStatement {
        return None;
    }
    only.named_children().next()
}

fn operand_count(form: &Form) -> usize {
    match form {
        Form::Chain(_, parts) => parts.len(),
        _ => 1,
    }
}

fn reads_hole(tree: &Tree) -> bool {
    match tree {
        Tree::Hole(_) => true,
        Tree::Leaf(_) => false,
        Tree::Node { children, .. } => children.iter().any(reads_hole),
    }
}

pub(super) fn form_reads_hole(form: &Form) -> bool {
    match form {
        Form::Chain(_, parts) => parts.iter().any(form_reads_hole),
        Form::Not(t) | Form::Atom(t) => reads_hole(t),
    }
}

/// Whether a tree names something besides its parameters, such as a call, a type or an
/// attribute, so it cannot match any comparison of the same shape.
pub fn names_something(tree: &Tree) -> bool {
    match tree {
        Tree::Leaf(text) => {
            text.starts_with(|c: char| c.is_alphabetic() || c == '_')
                && !matches!(
                    text.as_str(),
                    "not" | "in" | "is" | "and" | "or" | "is not" | "not in"
                )
        }
        Tree::Hole(_) => false,
        Tree::Node { children, .. } => children.iter().any(names_something),
    }
}

/// Whether a helper is specific enough to report: at least as many of its operands name
/// something as are built from parameters and operators alone. `bn <= capacity and
/// b0 >= -capacity` is not.
fn is_specific(form: &Form) -> bool {
    let Form::Chain(_, parts) = form else {
        return false;
    };
    let named = parts
        .iter()
        .filter(|part| match part {
            Form::Not(t) | Form::Atom(t) => names_something(t),
            Form::Chain(..) => is_specific(part),
        })
        .count();
    named >= 1 && named * 2 >= parts.len()
}

/// The helpers and sites of one parsed Python file.
pub fn file_forms(root: PyNode<'_>) -> FileForms {
    let mut forms = FileForms::default();
    for function in root
        .named_children()
        .filter(|n| n.kind() == SynKind::FunctionDefinition)
    {
        let Some(name) = function.field(SynField::Name).map(|n| n.text().to_owned()) else {
            continue;
        };
        let Some(returned) = single_return(function) else {
            continue;
        };
        let parameters = parameter_names(function);
        let helper = form(returned, &parameters, false);
        if operand_count(&helper) >= HELPER_OPERANDS
            && form_reads_hole(&helper)
            && is_specific(&helper)
        {
            forms.helpers.push(Helper {
                name,
                parameters: parameters.len(),
                form: helper,
            });
        }
    }
    collect_sites(root, &mut forms.sites);
    forms.validators = super::validators::extract_validators(root);
    forms
}

/// The name of the module-level one-`return` function whose return value is `node`.
fn whole_return_of(node: PyNode<'_>) -> Option<String> {
    let mut statement = node.parent()?;
    while statement.kind() == SynKind::ParenthesizedExpression {
        statement = statement.parent()?;
    }
    if statement.kind() != SynKind::ReturnStatement {
        return None;
    }
    let function = statement.parent()?.parent()?;
    if function.kind() != SynKind::FunctionDefinition {
        return None;
    }
    let returned = unwrap_parens(single_return(function)?);
    (returned.range() == node.range())
        .then(|| function.field(SynField::Name).map(|n| n.text().to_owned()))
        .flatten()
}

/// The name of the module-level function enclosing `node`.
fn module_function_of(node: PyNode<'_>) -> Option<String> {
    let mut at = node.parent();
    let mut function = None;
    while let Some(current) = at {
        if current.kind() == SynKind::FunctionDefinition {
            function = Some(current);
        }
        at = current.parent();
    }
    let function = function?;
    function
        .parent()
        .is_some_and(|p| p.kind() == SynKind::Module)
        .then(|| function.field(SynField::Name).map(|n| n.text().to_owned()))
        .flatten()
}

/// The site of one maximal `and`/`or`/`not` node, when it has enough operands.
fn site_of(node: PyNode<'_>) -> Option<Site> {
    let mut texts = Vec::new();
    if node.kind() == SynKind::BooleanOperator
        && let Some(word) = node.field(SynField::Operator).map(|o| o.text().to_owned())
    {
        let mut operands = Vec::new();
        chain_operands(node, &word, &mut operands);
        texts = operands.iter().map(|o| o.text().to_owned()).collect();
    }
    let site_form = form(node, &[], false);
    (operand_count(&site_form) >= HELPER_OPERANDS).then(|| Site {
        line: node.line(),
        form: site_form,
        texts,
        whole_return_of: whole_return_of(node),
        inside: module_function_of(node),
    })
}

/// The maximal `and`/`or`/`not` nodes under `node`.
fn chain_nodes<'t>(node: PyNode<'t>, out: &mut Vec<PyNode<'t>>) {
    if is_chain(node) {
        out.push(node);
        return;
    }
    for child in node.children() {
        chain_nodes(child, out);
    }
}

fn collect_sites(node: PyNode<'_>, sites: &mut Vec<Site>) {
    let mut nodes = Vec::new();
    chain_nodes(node, &mut nodes);
    sites.extend(nodes.into_iter().filter_map(site_of));
}

/// Unifies a helper tree with a site tree, binding each hole to one site subtree.
pub fn unify<'s>(template: &Tree, site: &'s Tree, binds: &mut Vec<Option<&'s Tree>>) -> bool {
    match (template, site) {
        (Tree::Hole(at), _) => {
            if let Some(bound) = binds[*at] {
                return same_tree(bound, site);
            }
            binds[*at] = Some(site);
            true
        }
        (Tree::Leaf(a), Tree::Leaf(b)) => a == b,
        (
            Tree::Node {
                kind: ka,
                children: ca,
                ..
            },
            Tree::Node {
                kind: kb,
                children: cb,
                ..
            },
        ) if ka == kb && ca.len() == cb.len() && is_unordered(ka) => {
            embed_trees(ca, cb, binds, &mut vec![false; cb.len()])
        }
        (
            Tree::Node {
                kind: ka,
                children: ca,
                ..
            },
            Tree::Node {
                kind: kb,
                children: cb,
                ..
            },
        ) => ka == kb && ca.len() == cb.len() && ca.iter().zip(cb).all(|(a, b)| unify(a, b, binds)),
        _ => false,
    }
}

/// Node kinds that start with this prefix match their children in any order, such as the
/// flattened sums and products of `untangle/inline-exported-expression`.
pub const UNORDERED: &str = "unordered:";

pub fn is_unordered(kind: &str) -> bool {
    kind.starts_with(UNORDERED)
}

/// Assigns each template tree to a distinct site tree that unifies with it, trying site trees
/// in order and backtracking over bindings.
pub fn embed_trees<'s>(
    template: &[Tree],
    site: &'s [Tree],
    binds: &mut Vec<Option<&'s Tree>>,
    used: &mut [bool],
) -> bool {
    let Some((first, rest)) = template.split_first() else {
        return true;
    };
    for at in 0..site.len() {
        if used[at] {
            continue;
        }
        let saved = binds.clone();
        if unify(first, &site[at], binds) {
            used[at] = true;
            if embed_trees(rest, site, binds, used) {
                return true;
            }
            used[at] = false;
        }
        *binds = saved;
    }
    false
}

fn same_tree(a: &Tree, b: &Tree) -> bool {
    if let (Tree::Node { kind, .. }, Tree::Node { kind: other, .. }) = (a, b)
        && kind == other
        && is_unordered(kind)
    {
        let (mut x, mut y) = (String::new(), String::new());
        tree_key(a, &mut x);
        tree_key(b, &mut y);
        return x == y;
    }
    match (a, b) {
        (Tree::Leaf(x), Tree::Leaf(y)) => x == y,
        (
            Tree::Node {
                kind: ka,
                children: ca,
                ..
            },
            Tree::Node {
                kind: kb,
                children: cb,
                ..
            },
        ) => ka == kb && ca.len() == cb.len() && ca.iter().zip(cb).all(|(x, y)| same_tree(x, y)),
        (Tree::Hole(x), Tree::Hole(y)) => x == y,
        _ => false,
    }
}

fn unify_form<'s>(template: &Form, site: &'s Form, binds: &mut Vec<Option<&'s Tree>>) -> bool {
    match (template, site) {
        (Form::Atom(a), Form::Atom(b)) | (Form::Not(a), Form::Not(b)) => unify(a, b, binds),
        (Form::Chain(ca, pa), Form::Chain(cb, pb)) => {
            ca == cb
                && pa.len() == pb.len()
                && embed(pa, pb, binds, &mut vec![false; pb.len()]).is_some()
        }
        _ => false,
    }
}

/// Assigns each template operand to a distinct site operand that unifies with it, returning
/// the site positions used. Backtracks over bindings.
fn embed<'s>(
    template: &[Form],
    site: &'s [Form],
    binds: &mut Vec<Option<&'s Tree>>,
    used: &mut Vec<bool>,
) -> Option<Vec<usize>> {
    let Some((first, rest)) = template.split_first() else {
        return Some(Vec::new());
    };
    for at in 0..site.len() {
        if used[at] {
            continue;
        }
        let saved = binds.clone();
        if unify_form(first, &site[at], binds) {
            used[at] = true;
            if let Some(mut positions) = embed(rest, site, binds, used) {
                positions.insert(0, at);
                return Some(positions);
            }
            used[at] = false;
        }
        *binds = saved;
    }
    None
}

fn negated(form: &Form) -> Form {
    match form {
        Form::Chain(c, parts) => Form::Chain(c.flip(), parts.iter().map(negated).collect()),
        Form::Not(t) => Form::Atom(t.clone()),
        Form::Atom(t) => {
            if let Tree::Node {
                kind,
                text,
                children,
            } = t
                && kind == "comparison_operator"
                && let [left, Tree::Leaf(op), right] = children.as_slice()
                && let Some(flip) = flipped(op)
            {
                return Form::Atom(Tree::Node {
                    kind: kind.clone(),
                    text: text.clone(),
                    children: vec![left.clone(), Tree::Leaf(flip.to_owned()), right.clone()],
                });
            }
            Form::Not(t.clone())
        }
    }
}

/// The shape of a tree without source text, so helpers that differ only in parameter names
/// share one key.
pub fn tree_key(tree: &Tree, out: &mut String) {
    match tree {
        Tree::Leaf(text) => out.push_str(text),
        Tree::Hole(at) => {
            out.push('?');
            out.push_str(&at.to_string());
        }
        Tree::Node { kind, children, .. } => {
            out.push_str(kind);
            out.push('(');
            let mut keys: Vec<String> = children
                .iter()
                .map(|child| {
                    let mut key = String::new();
                    tree_key(child, &mut key);
                    key
                })
                .collect();
            if is_unordered(kind) {
                keys.sort();
            }
            for key in keys {
                out.push_str(&key);
                out.push(' ');
            }
            out.push(')');
        }
    }
}

pub(super) fn form_key(form: &Form, out: &mut String) {
    match form {
        Form::Chain(connective, parts) => {
            out.push_str(connective.word());
            out.push('[');
            let mut keys: Vec<String> = parts
                .iter()
                .map(|part| {
                    let mut key = String::new();
                    form_key(part, &mut key);
                    key
                })
                .collect();
            keys.sort();
            out.push_str(&keys.join(";"));
            out.push(']');
        }
        Form::Not(tree) => {
            out.push('!');
            tree_key(tree, out);
        }
        Form::Atom(tree) => tree_key(tree, out),
    }
}

fn is_literal(tree: &Tree) -> bool {
    match tree {
        Tree::Leaf(text) => text
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit() || c == '"' || c == '\''),
        Tree::Node { kind, .. } => matches!(
            kind.as_str(),
            "integer" | "float" | "string" | "true" | "false" | "none" | "unary_operator"
        ),
        Tree::Hole(_) => false,
    }
}

pub fn render(tree: &Tree) -> String {
    match tree {
        Tree::Leaf(text) | Tree::Node { text, .. } => text.clone(),
        Tree::Hole(at) => format!("?{at}"),
    }
}

/// A helper with the module that defines it.
struct Candidate<'h> {
    path: &'h str,
    module: &'h str,
    helper: &'h Helper,
}

/// How a site matched a helper: the call text, the site operands it replaces, and how many
/// parameters took a literal.
struct Match {
    call: String,
    replaced: Vec<usize>,
    literals: usize,
}

fn match_site(helper: &Helper, site: &Site) -> Option<Match> {
    for (template, prefix) in [(helper.form.clone(), ""), (negated(&helper.form), "not ")] {
        let mut binds = vec![None; helper.parameters];
        let call = |binds: &[Option<&Tree>]| {
            let args: Option<Vec<String>> = binds.iter().map(|b| b.map(render)).collect();
            let literals = binds.iter().flatten().filter(|b| is_literal(b)).count();
            args.map(|args| {
                (
                    format!("{prefix}{}({})", helper.name, args.join(", ")),
                    literals,
                )
            })
        };
        if unify_form(&template, &site.form, &mut binds) {
            if let Some((call, literals)) = call(&binds) {
                return Some(Match {
                    call,
                    replaced: (0..site.texts.len()).collect(),
                    literals,
                });
            }
            continue;
        }
        let (Form::Chain(tc, tparts), Form::Chain(sc, sparts)) = (&template, &site.form) else {
            continue;
        };
        if tc != sc || tparts.len() >= sparts.len() || sparts.len() != site.texts.len() {
            continue;
        }
        let mut binds = vec![None; helper.parameters];
        if let Some(mut replaced) =
            embed(tparts, sparts, &mut binds, &mut vec![false; sparts.len()])
            && let Some((call, literals)) = call(&binds)
        {
            replaced.sort_unstable();
            return Some(Match {
                call,
                replaced,
                literals,
            });
        }
    }
    None
}

/// The suggested expression: the call in place of the first replaced operand, the other
/// operands kept in order.
fn rewritten(site: &Site, found: &Match) -> String {
    let Form::Chain(connective, _) = &site.form else {
        return found.call.clone();
    };
    if found.replaced.len() == site.texts.len() || site.texts.is_empty() {
        return found.call.clone();
    }
    let first = found.replaced[0];
    let parts: Vec<&str> = (0..site.texts.len())
        .filter_map(|at| {
            if at == first {
                Some(found.call.as_str())
            } else if found.replaced.contains(&at) {
                None
            } else {
                Some(site.texts[at].as_str())
            }
        })
        .collect();
    parts.join(&format!(" {} ", connective.word()))
}

/// Reports the sites of `files` that spell out a helper of any file. Each input is a file's
/// shown path, its dotted module name, and its forms.
pub fn inline_copies(files: &[(&str, Option<&str>, &FileForms)]) -> Vec<InlineCopy> {
    let mut by_form: BTreeMap<String, Vec<Candidate<'_>>> = BTreeMap::new();
    for &(path, module, forms) in files {
        let Some(module) = module else {
            continue;
        };
        for helper in &forms.helpers {
            let mut key = format!("{}:", helper.parameters);
            form_key(&helper.form, &mut key);
            by_form.entry(key).or_default().push(Candidate {
                path,
                module,
                helper,
            });
        }
    }
    if by_form.is_empty() {
        return Vec::new();
    }
    let canonical: Vec<Vec<Candidate<'_>>> = by_form
        .into_values()
        .map(|mut group| {
            group.sort_by_key(|c| {
                (
                    c.helper.name.starts_with('_'),
                    c.module.matches('.').count(),
                    c.module.to_owned(),
                    c.helper.name.clone(),
                )
            });
            group
        })
        .collect();
    let mut copies = Vec::new();
    for &(path, module, forms) in files {
        for site in &forms.sites {
            let mut best: Option<(&Candidate<'_>, Match, (usize, usize))> = None;
            for group in &canonical {
                let chosen = &group[0];
                if group.iter().any(|c| {
                    Some(c.module) == module
                        && site.inside.as_deref() == Some(c.helper.name.as_str())
                }) {
                    continue;
                }
                let Some(found) = match_site(chosen.helper, site) else {
                    continue;
                };
                let whole = found.replaced.len() == site.texts.len() || site.texts.is_empty();
                if whole && site.whole_return_of.is_some() {
                    continue;
                }
                let rank = (
                    found.literals,
                    usize::MAX - operand_count(&chosen.helper.form),
                );
                if best.as_ref().is_none_or(|(_, _, r)| rank < *r) {
                    best = Some((chosen, found, rank));
                }
            }
            let Some((chosen, found, _)) = best else {
                continue;
            };
            let message = format!(
                "This condition spells out `{}` from `{}`. Write `{}` instead.",
                chosen.helper.name,
                chosen.module,
                rewritten(site, &found),
            );
            copies.push(InlineCopy {
                path: path.to_owned(),
                line: site.line,
                helper: chosen.helper.name.clone(),
                helper_path: chosen.path.to_owned(),
                message,
            });
        }
    }
    copies.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
    copies
}

/// The byte range and replacement text of the inline copy of `helper` that starts on `line`
/// of `site_root`, with `helper` read from `helper_root` (dynd/xpd#124). `None` when no
/// copy starts there, the copy holds a comment that the rewrite would drop, or the copy is
/// the return value of a one-return function: rewriting another helper's body changes its
/// form, so a later pass would match the call sites just fixed against it.
pub fn inline_copy_edit(
    site_root: PyNode<'_>,
    line: usize,
    helper_root: PyNode<'_>,
    helper: &str,
) -> Option<(Range<usize>, String)> {
    let forms = file_forms(helper_root);
    let helper = forms.helpers.iter().find(|h| h.name == helper)?;
    let mut nodes = Vec::new();
    chain_nodes(site_root, &mut nodes);
    nodes
        .into_iter()
        .filter(|node| node.line() == line)
        .filter(|node| !node.dfs().any(|n| n.kind() == SynKind::Comment))
        .find_map(|node| {
            let site = site_of(node).filter(|site| site.whole_return_of.is_none())?;
            let found = match_site(helper, &site)?;
            Some((node.range(), rewritten(&site, &found)))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::tests::on;
    use xpd_python::SyntaxView;

    const HELPERS: &str = "import numpy as np\n\n\ndef integer_scalar(value: object) -> bool:\n    \"\"\"Doc.\"\"\"\n    return isinstance(value, (int, np.integer)) and not isinstance(value, bool)\n\n\n\ndef capacity_ok(b0, bn, capacity):\n    return bn <= capacity and b0 >= -capacity\n";

    /// One row: a label, the code of a second module, and the suggestion `inline-project-helper`
    /// gives for it, or `None` when it stays quiet.
    type Row = (&'static str, &'static str, Option<&'static str>);

    /// A test spells out `integer_scalar` when it equals the helper's body or its negation after
    /// De Morgan, operand reordering and renaming, as a whole or as part of a longer chain
    /// (dynd/xpd#113). Other type tuples, a hole bound to two different names, another one-return
    /// function whose whole body is the copy, single-operand tests, and helpers such as
    /// `capacity_ok` built only from parameters and operators stay quiet.
    const ROWS: &[Row] = &[
        (
            "negated copy",
            "def f(rows):\n    if isinstance(rows, bool) or not isinstance(rows, (int, np.integer)):\n        raise TypeError\n",
            Some("`not integer_scalar(rows)`"),
        ),
        (
            "negated copy with an extra disjunct",
            "def f(n):\n    if isinstance(n, bool) or not isinstance(n, (int, np.integer)) or n < 1:\n        raise ValueError\n",
            Some("`not integer_scalar(n) or n < 1`"),
        ),
        (
            "positive copy, operands swapped, attribute argument",
            "def f(self):\n    return not isinstance(self.k, bool) and isinstance(self.k, (int, np.integer)) and self.k > 0\n",
            Some("`integer_scalar(self.k) and self.k > 0`"),
        ),
        (
            "parenthesized negation",
            "def f(x):\n    assert not (isinstance(x, (int, np.integer)) and not isinstance(x, bool))\n",
            Some("`not integer_scalar(x)`"),
        ),
        (
            "other type tuple",
            "def f(x):\n    if isinstance(x, bool) or not isinstance(x, int):\n        raise TypeError\n",
            None,
        ),
        (
            "hole bound to two names",
            "def f(x, y):\n    if isinstance(x, bool) or not isinstance(y, (int, np.integer)):\n        raise TypeError\n",
            None,
        ),
        (
            "whole body of another one-return function",
            "def is_nonbool_int(val):\n    return isinstance(val, (int, np.integer)) and not isinstance(val, bool)\n",
            None,
        ),
        (
            "helper of parameters and operators only",
            "def f(lo, hi, cap):\n    if hi <= cap and lo >= -cap:\n        return True\n",
            None,
        ),
        (
            "one operand",
            "def f(x):\n    if not isinstance(x, (int, np.integer)):\n        raise TypeError\n",
            None,
        ),
    ];

    #[test]
    fn inline_project_helper_boundary_table() {
        let helpers = on(HELPERS, file_forms);
        for &(label, code, expected) in ROWS {
            let site = on(code, file_forms);
            let files = [
                ("pkg/_checks.py", Some("pkg._checks"), &helpers),
                ("pkg/user.py", Some("pkg.user"), &site),
            ];
            let copies = inline_copies(&files);
            let found = copies
                .iter()
                .find(|c| c.path == "pkg/user.py")
                .map(|c| c.message.clone());
            match expected {
                Some(call) => assert!(
                    found.as_deref().is_some_and(|m| m.contains(call)),
                    "{label}: {found:?}"
                ),
                None => assert!(found.is_none(), "{label}: {found:?}"),
            }
        }
    }

    /// One row: a label, the code of a second module, the 1-based line of the reported site, and
    /// the text `inline_copy_edit` writes over the site, or `None` when it leaves the site alone.
    type EditRow = (&'static str, &'static str, usize, Option<&'static str>);

    /// The executable fix replaces the whole maximal condition with the suggestion and keeps the
    /// operands the helper does not cover (dynd/xpd#124). A condition holding a comment, the body
    /// of another one-return helper, a line without a copy, and a helper the other module does not
    /// define get no edit.
    const EDIT_ROWS: &[EditRow] = &[
        (
            "negated copy with an extra disjunct",
            "def f(n):\n    if isinstance(n, bool) or not isinstance(n, (int, np.integer)) or n < 1:\n        raise ValueError\n",
            2,
            Some("not integer_scalar(n) or n < 1"),
        ),
        (
            "whole positive copy",
            "def f(x):\n    ok = isinstance(x, (int, np.integer)) and not isinstance(x, bool)\n    return ok\n",
            2,
            Some("integer_scalar(x)"),
        ),
        (
            "comment inside the condition",
            "def f(x):\n    ok = (\n        isinstance(x, (int, np.integer))  # numbers\n        and not isinstance(x, bool)\n    )\n    return ok\n",
            3,
            None,
        ),
        (
            "body of another one-return helper",
            "def positive(x):\n    return isinstance(x, (int, np.integer)) and not isinstance(x, bool) and x > 0\n",
            2,
            None,
        ),
        (
            "parenthesized body of another one-return helper",
            "def positive(x):\n    return (\n        isinstance(x, (int, np.integer)) and not isinstance(x, bool) and x > 0\n    )\n",
            3,
            None,
        ),
        (
            "other line",
            "def f(n):\n    if isinstance(n, bool) or not isinstance(n, (int, np.integer)) or n < 1:\n        raise ValueError\n",
            1,
            None,
        ),
    ];

    #[test]
    fn inline_copy_edit_boundary_table() {
        let view = SyntaxView::parse(HELPERS);
        let helpers = view.root(HELPERS);
        for &(label, code, line, expected) in EDIT_ROWS {
            let view = SyntaxView::parse(code);
            let site = view.root(code);
            let edit = inline_copy_edit(site, line, helpers, "integer_scalar");
            assert_eq!(
                edit.as_ref().map(|(_, text)| text.as_str()),
                expected,
                "{label}"
            );
            if let Some((range, _)) = edit {
                assert!(
                    site.source()[range].contains("isinstance"),
                    "{label}: range covers the condition"
                );
            }
        }
        let code = EDIT_ROWS[0].1;
        let view = SyntaxView::parse(code);
        assert!(
            inline_copy_edit(view.root(code), 2, helpers, "capacity_ok").is_none(),
            "helper that the site does not copy"
        );
    }

    fn tree_of(code: &str, holes: &[&str]) -> Tree {
        let holes: Vec<String> = holes.iter().map(|&hole| hole.to_owned()).collect();
        on(code, |root| {
            let value = root.child(0).and_then(|statement| statement.child(0));
            tree(value.unwrap(), &holes)
        })
    }

    /// The return identities and the cache store trees as JSON, so the names and the texts of a
    /// tree are a format.
    #[test]
    fn a_tree_keeps_its_json() {
        let leaf = |text: &str| Tree::Leaf(text.to_owned());
        let node = |kind: &str, text: &str, children: Vec<Tree>| Tree::Node {
            kind: kind.to_owned(),
            text: text.to_owned(),
            children,
        };
        let found = tree_of("f(x, (y))\n", &["x"]);
        let expected = node(
            "call",
            "f(x, (y))",
            vec![
                leaf("f"),
                node(
                    "argument_list",
                    "(x, (y))",
                    vec![leaf("("), Tree::Hole(0), leaf("y"), leaf(")")],
                ),
            ],
        );
        assert_eq!(found, expected);
        let json = serde_json::to_string(&found).unwrap();
        assert_eq!(
            json,
            r#"{"Node":{"kind":"call","text":"f(x, (y))","children":[{"Leaf":"f"},{"Node":{"kind":"argument_list","text":"(x, (y))","children":[{"Leaf":"("},{"Hole":0},{"Leaf":"y"},{"Leaf":")"}]}}]}}"#
        );
        assert_eq!(serde_json::from_str::<Tree>(&json).unwrap(), expected);
    }

    #[test]
    fn a_hole_binds_one_tree() {
        let template = tree_of("f(x, x)\n", &["x"]);
        for (code, bound) in [
            ("f(a.b, a.b)\n", Some("a.b")),
            ("f((a), a)\n", Some("a")),
            ("f(a, b)\n", None),
            ("g(a, a)\n", None),
            ("f(a)\n", None),
        ] {
            let site = tree_of(code, &[]);
            let mut binds = vec![None];
            let found = unify(&template, &site, &mut binds)
                .then(|| binds[0].map(render))
                .flatten();
            assert_eq!(found.as_deref(), bound, "{code}");
        }
    }
}
