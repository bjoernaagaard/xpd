//! Look-alikes: functions, classes and modules that are no copy of one another and still do
//! much the same work. Two definitions are alike when most of their code is the same once the
//! names of variables and the values of literals are set aside, and more so when they also
//! share their parameters or the words of their names. A copy or a near copy has the same
//! structure, which `copy` and `near-copy` report. A look-alike may order its statements another
//! way, add a branch or leave one out.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};

use serde::{Deserialize, Serialize};

use crate::python_ast as twins;
use crate::syntax::Node;

/// The fewest tokens of a function or class for commit-time `python/look-alike-definition`
/// reporting. Twice the advisory floor so merging two definitions into one parameterized
/// definition plus callers deletes code instead of adding wrapper overhead, while remaining
/// invariant to line wrapping by formatters.
const COMMIT_TOKENS: usize = 80;
/// For short helpers require the complete normalized sequence, not overlapping runs.
const SHORT_HELPER_TOKENS: usize = 40;
/// The fewest body tokens of a module function compared as an exact short clone. Bodies under
/// `SHORT_HELPER_TOKENS` qualify only when they call or read an attribute and one side of the
/// pair has a public name.
const SHORT_CLONE_TOKENS: usize = 12;
/// How many tokens in a row make one piece of code that two definitions can share.
const RUN: usize = 3;
/// The share of code, in percent, that makes two definitions alike on its own.
const ALIKE_PERCENT: usize = 80;
/// The fewest parameters that make equal parameter lists a sign of the same job.
const PARAMETERS: usize = 2;
/// How many sketch values describe the code of one definition.
const SKETCH: usize = 16;
/// How many sketch values two definitions must share in a row to be compared.
const BAND: usize = 2;
/// The most definitions in one group of candidates. A larger group is boilerplate.
const CROWD: usize = 48;
/// How many names the evidence of a finding lists.
const NAMES_SHOWN: usize = 4;

/// Parameter-coercion wrappers whose boilerplate lines or inline parameter wraps should not
/// inflate structural similarity between otherwise distinct formulas.
const COERCION_CALLS: &[&str] = &[
    "array",
    "asanyarray",
    "asarray",
    "ascontiguousarray",
    "atleast_1d",
    "atleast_2d",
    "bool",
    "float",
    "int",
    "str",
];
/// Calls whose string literal arguments define the mathematical or query formula itself and must
/// therefore keep their exact text during clone normalization.
const FORMULA_CALLS: &[&str] = &[
    "compile",
    "einsum",
    "einsum_path",
    "eval",
    "findall",
    "fullmatch",
    "match",
    "query",
    "search",
    "sub",
];

/// The syntax kinds of a function or method, in the languages ast-grep parses.
const FUNCTIONS: [&str; 6] = [
    "function_definition",
    "function_declaration",
    "function_item",
    "method_definition",
    "method_declaration",
    "method",
];
/// The syntax kinds of a class.
const CLASSES: [&str; 3] = ["class_definition", "class_declaration", "class"];
/// The parameter names that every method of a language carries.
const RECEIVERS: [&str; 3] = ["self", "cls", "this"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) enum DefinitionKind {
    Function,
    Class,
    Module,
}

impl DefinitionKind {
    fn singular(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Class => "class",
            Self::Module => "module",
        }
    }

    fn plural(self) -> &'static str {
        match self {
            Self::Function => "functions",
            Self::Class => "classes",
            Self::Module => "modules",
        }
    }
}

/// One function, class or module of a file, as far as look-alikes need it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct Definition {
    kind: DefinitionKind,
    /// The name as the code writes it. Empty for a module, whose name is its file.
    name: String,
    /// Line span of the enclosing class when this definition is a direct method of a class.
    enclosing_class: Option<(usize, usize)>,
    /// Name of the enclosing class when this definition is a direct method of a class.
    #[serde(default)]
    enclosing_class_name: Option<String>,
    /// The parameter names in order, without the receiver of a method.
    parameters: Vec<String>,
    /// The first and the last line, counted from 1.
    lines: (usize, usize),
    short_body: Option<u64>,
    /// Whether the body is under `SHORT_HELPER_TOKENS`, so a match needs one public side.
    #[serde(default)]
    tiny: bool,
    /// Each run of tokens of the definition, once, with variable names and literal values
    /// set aside. Sorted.
    runs: Vec<u64>,
}

/// Semantic category of a leaf token during clone normalization.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LeafRole {
    Other,
    Name,
    KeywordName,
    StringLiteral,
    FormulaString,
    NumericLiteral,
}

/// One token of a file, borrowing its slice from the module text.
struct Leaf<'a> {
    text: &'a str,
    kind: u16,
    role: LeafRole,
}

/// A definition before its tokens are known: what it is and where its tokens start and end.
struct Span {
    kind: DefinitionKind,
    module_function: bool,
    name: String,
    enclosing_class: Option<(usize, usize)>,
    enclosing_class_name: Option<String>,
    parameters: Vec<String>,
    /// The parameters and local names of a function, bound by first use in short bodies.
    locals: BTreeSet<String>,
    lines: (usize, usize),
    leaves: (usize, usize),
}

fn hash_of(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// The first name below `node`, which for a parameter is the name of the parameter.
fn first_name(node: &Node<'_>) -> Option<String> {
    if node.children().len() == 0 {
        return node
            .kind()
            .contains("identifier")
            .then(|| node.text().into_owned());
    }
    node.children().find_map(|child| first_name(&child))
}

fn parameters_of(node: &Node<'_>) -> Vec<String> {
    let Some(list) = node.field("parameters") else {
        return Vec::new();
    };
    list.children()
        .filter(Node::is_named)
        .filter_map(|parameter| first_name(&parameter))
        .filter(|name| !RECEIVERS.contains(&name.as_str()))
        .collect()
}

/// Whether a leaf is formatting-only punctuation that a formatter may add or remove without
/// changing syntax meaning (a trailing comma or grouping parentheses around a tuple/expression).
fn is_formatting_punctuation(node: &Node<'_>) -> bool {
    let text = node.text();
    if text == "," {
        let mut next = node.next();
        while let Some(sibling) = next {
            if !sibling.kind().contains("comment") {
                return matches!(&*sibling.text(), ")" | "]" | "}");
            }
            next = sibling.next();
        }
        return false;
    }
    if matches!(&*text, "(" | ")") {
        return node
            .parent()
            .is_some_and(|parent| matches!(&*parent.kind(), "tuple" | "parenthesized_expression"));
    }
    false
}

/// Returns the single parameter identifier wrapped by a simple coercion call such as
/// `np.asarray(price, dtype=np.float64)` or `float(x)`.
fn coerced_param_arg<'t>(call: &Node<'t>, params: &[String]) -> Option<Node<'t>> {
    if call.kind() != "call" || params.is_empty() {
        return None;
    }
    let callee = twins::called_method_name(call)?;
    if !COERCION_CALLS.contains(&callee.as_str()) {
        return None;
    }
    let args = call.field("arguments")?;
    let mut positional = args
        .named_children()
        .filter(|arg| arg.kind() != "keyword_argument");
    let first = positional.next()?;
    if positional.next().is_some() || first.kind() != "identifier" {
        return None;
    }
    params
        .iter()
        .any(|p| p == first.text().as_ref())
        .then_some(first)
}

/// Whether `node` is a standalone parameter coercion statement (`p = np.asarray(price, ...)`).
fn is_param_coercion_stmt(node: &Node<'_>, params: &[String]) -> bool {
    if node.kind() != "expression_statement" || params.is_empty() {
        return false;
    }
    let Some(assign) = node
        .named_children()
        .next()
        .filter(|n| n.kind() == "assignment")
    else {
        return false;
    };
    assign
        .field("left")
        .is_some_and(|left| left.kind() == "identifier")
        && assign
            .field("right")
            .is_some_and(|right| coerced_param_arg(&right, params).is_some())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LiteralMode {
    Normalize,
    PreserveFormula,
}

struct SpanWalk<'a> {
    source: &'a str,
    base: usize,
    leaves: Vec<Leaf<'a>>,
    spans: Vec<Span>,
}

fn leaf_role(
    node: &Node<'_>,
    kind: &str,
    range: std::ops::Range<usize>,
    literal_mode: LiteralMode,
) -> LeafRole {
    if kind.contains("string") {
        if literal_mode == LiteralMode::PreserveFormula {
            LeafRole::FormulaString
        } else {
            LeafRole::StringLiteral
        }
    } else if ["integer", "float", "number"]
        .iter()
        .any(|literal| kind.contains(literal))
    {
        LeafRole::NumericLiteral
    } else if kind.contains("identifier") {
        let is_kw = node.parent().is_some_and(|parent| {
            parent.kind() == "keyword_argument"
                && parent
                    .field("name")
                    .is_some_and(|name| name.range() == range)
        });
        if is_kw {
            LeafRole::KeywordName
        } else {
            LeafRole::Name
        }
    } else {
        LeafRole::Other
    }
}

impl SpanWalk<'_> {
    fn visit(
        &mut self,
        node: &Node<'_>,
        enclosing_class: Option<((usize, usize), &str)>,
        current_params: &[String],
        literal_mode: LiteralMode,
    ) {
        if twins::is_docstring(node)
            || node.kind() == "type"
            || is_param_coercion_stmt(node, current_params)
        {
            return;
        }
        if let Some(arg) = coerced_param_arg(node, current_params)
            .or_else(|| crate::untangle::inline_expressions::stripped_wrapper(node))
        {
            self.visit(&arg, enclosing_class, current_params, literal_mode);
            return;
        }
        let children = node.children();
        if children.len() == 0 {
            let kind = node.kind();
            if !kind.contains("comment") && !is_formatting_punctuation(node) {
                let range = node.range();
                let text = self
                    .source
                    .get(range.start.saturating_sub(self.base)..range.end.saturating_sub(self.base))
                    .unwrap_or("");
                let role = leaf_role(node, &kind, range, literal_mode);
                self.leaves.push(Leaf {
                    text,
                    kind: node.kind_id(),
                    role,
                });
            }
            return;
        }
        let kind = node.kind();
        let defined = if FUNCTIONS.contains(&kind.as_ref()) {
            Some(DefinitionKind::Function)
        } else if CLASSES.contains(&kind.as_ref()) {
            Some(DefinitionKind::Class)
        } else {
            None
        };
        let first = self.leaves.len();
        let span_lines = (node.start_pos().line() + 1, node.end_pos().line() + 1);
        let class_name_owned = (defined == Some(DefinitionKind::Class))
            .then(|| node.field("name").map(|n| n.text().into_owned()))
            .flatten();
        let child_enclosing_class = match defined {
            Some(DefinitionKind::Class) => {
                class_name_owned.as_deref().map(|cname| (span_lines, cname))
            }
            Some(DefinitionKind::Function) => None,
            _ => enclosing_class,
        };
        let fn_params = (defined == Some(DefinitionKind::Function)).then(|| parameters_of(node));
        let child_params = fn_params.as_deref().unwrap_or(current_params);
        let body_range = (defined == Some(DefinitionKind::Function))
            .then(|| node.field("body").map(|body| body.range()))
            .flatten();
        let is_formula_call = kind == "call"
            && twins::called_method_name(node)
                .is_some_and(|name| FORMULA_CALLS.contains(&name.as_str()));
        let args_range = is_formula_call
            .then(|| node.field("arguments").map(|a| a.range()))
            .flatten();
        let mut body_leaves: Option<(usize, usize)> = None;
        for child in children {
            let child_mode = if literal_mode == LiteralMode::PreserveFormula
                || args_range.as_ref().is_some_and(|r| child.range() == *r)
            {
                LiteralMode::PreserveFormula
            } else {
                LiteralMode::Normalize
            };
            let is_body = body_range.as_ref().is_some_and(|r| child.range() == *r);
            let child_first = self.leaves.len();
            self.visit(&child, child_enclosing_class, child_params, child_mode);
            if is_body {
                body_leaves = Some((child_first, self.leaves.len()));
            }
        }
        let (Some(kind), Some(name)) = (defined, node.field("name")) else {
            return;
        };
        self.spans.push(Span {
            kind,
            module_function: kind == DefinitionKind::Function
                && node.parent().is_some_and(|p| p.kind() == "module"),
            name: name.text().into_owned(),
            enclosing_class: (kind == DefinitionKind::Function)
                .then_some(enclosing_class.map(|(lines, _)| lines))
                .flatten(),
            enclosing_class_name: (kind == DefinitionKind::Function)
                .then_some(enclosing_class.map(|(_, cname)| cname.to_owned()))
                .flatten(),
            locals: if kind == DefinitionKind::Function {
                locals_of(node, fn_params.as_deref().unwrap_or_default())
            } else {
                BTreeSet::new()
            },
            parameters: fn_params.unwrap_or_else(|| parameters_of(node)),
            lines: span_lines,
            leaves: body_leaves.unwrap_or((first, self.leaves.len())),
        });
    }
}

/// What `leaves[at]` contributes to a run of a function. Called names, attributes, keyword
/// argument names, paths such as `Self::Active`, and numeric constants keep their text because
/// they define the API or formula; local variable names and non-formula string literals count by
/// their syntax kind alone.
fn function_token(leaves: &[Leaf<'_>], at: usize) -> u64 {
    let leaf = &leaves[at];
    match leaf.role {
        LeafRole::StringLiteral => hash_of(leaf.kind),
        LeafRole::Name if is_plain_name(leaves, at) => hash_of(leaf.kind),
        _ => hash_of(leaf.text),
    }
}

/// Whether `leaves[at]` is a name that is neither called nor read as an attribute.
fn is_plain_name(leaves: &[Leaf<'_>], at: usize) -> bool {
    let declared = at > 0 && matches!(leaves[at - 1].text, "def" | "fn" | "function");
    let called = !declared && leaves.get(at + 1).is_some_and(|next| next.text == "(");
    let attribute = at > 0 && matches!(leaves[at - 1].text, "." | "::");
    leaves[at].role == LeafRole::Name && !called && !attribute
}

/// The tokens of a short function body with its parameters and assigned names bound by first
/// use (`#0`, `#1`, ...), so renamed and reordered parameters give the same sequence while
/// `a / b` and `b / a` stay apart. Free names such as `np`, `int` or a module constant keep
/// their text. A `tiny` body also keeps its string literals, so one-call wrappers that pass
/// other messages to the same callee stay apart.
fn bound_tokens(
    leaves: &[Leaf<'_>],
    (first, end): (usize, usize),
    locals: &BTreeSet<String>,
    tiny: bool,
) -> Vec<u64> {
    let mut order: HashMap<&str, usize> = HashMap::new();
    (first..end)
        .map(|at| {
            let leaf = &leaves[at];
            if is_plain_name(leaves, at) && locals.contains(leaf.text) {
                let next = order.len();
                hash_of(("bound", *order.entry(leaf.text).or_insert(next)))
            } else if is_plain_name(leaves, at) || (tiny && leaf.role == LeafRole::StringLiteral) {
                hash_of(leaf.text)
            } else {
                function_token(leaves, at)
            }
        })
        .collect()
}

/// The names a function binds: its parameters, assignment and `for` targets, walrus names and
/// `as` aliases, including those in parameter-coercion statements the token walk skips.
/// Nested functions and classes keep their own names.
fn locals_of(function: &Node<'_>, parameters: &[String]) -> BTreeSet<String> {
    fn targets(node: &Node<'_>, out: &mut BTreeSet<String>) {
        match &*node.kind() {
            "identifier" => {
                out.insert(node.text().into_owned());
            }
            "pattern_list"
            | "tuple_pattern"
            | "list_pattern"
            | "tuple"
            | "list"
            | "list_splat_pattern"
            | "parenthesized_expression" => {
                for child in node.named_children() {
                    targets(&child, out);
                }
            }
            _ => {}
        }
    }
    fn walk(node: &Node<'_>, out: &mut BTreeSet<String>) {
        for child in node.children() {
            let kind = child.kind();
            if FUNCTIONS.contains(&kind.as_ref()) || CLASSES.contains(&kind.as_ref()) {
                continue;
            }
            match &*kind {
                "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => {
                    if let Some(left) = child.field("left") {
                        targets(&left, out);
                    }
                }
                "named_expression" => {
                    if let Some(name) = child.field("name") {
                        targets(&name, out);
                    }
                }
                "identifier" if child.prev().is_some_and(|p| p.text() == "as") => {
                    out.insert(child.text().into_owned());
                }
                "as_pattern_target" => {
                    for name in child.named_children() {
                        targets(&name, out);
                    }
                }
                _ => {}
            }
            walk(&child, out);
        }
    }
    let mut out: BTreeSet<String> = parameters.iter().cloned().collect();
    if let Some(body) = function.field("body") {
        walk(&body, &mut out);
    }
    out
}

/// Whether a body calls something or reads an attribute, so it does more than arithmetic.
fn calls_or_reads_attribute(leaves: &[Leaf<'_>], (first, end): (usize, usize)) -> bool {
    (first..end).any(|at| {
        (leaves[at].text == "(" && at > first && leaves[at - 1].role == LeafRole::Name)
            || leaves[at].text == "."
    })
}

/// What `leaf` contributes to a run of a class or a module. Every name keeps its text, because
/// two classes that declare other fields are other classes, however alike their layout is.
fn declaration_token(leaf: &Leaf<'_>) -> u64 {
    match leaf.role {
        LeafRole::StringLiteral | LeafRole::FormulaString | LeafRole::NumericLiteral => {
            hash_of(leaf.kind)
        }
        _ => hash_of(leaf.text),
    }
}

/// How many lines at the top of a file may say that a tool wrote it.
const HEADER_LINES: usize = 20;

/// Whether the top of `text` says that a tool wrote the file, which nobody refactors by hand.
fn is_marked_generated(text: &str) -> bool {
    (text.lines().take(HEADER_LINES))
        .any(|line| line.contains("DO NOT EDIT") || line.contains("@generated"))
}

/// The functions and classes of the tree below `root`, and the module as a whole. None for a
/// file that a tool wrote.
pub(crate) fn definitions(root: &Node<'_>) -> Vec<Definition> {
    let source = root.text();
    if is_marked_generated(&source) {
        return Vec::new();
    }
    let base = root.range().start;
    let mut walk = SpanWalk {
        source: &source,
        base,
        leaves: Vec::new(),
        spans: Vec::new(),
    };
    walk.visit(root, None, &[], LiteralMode::Normalize);
    let leaves = walk.leaves;
    let mut spans = walk.spans;
    spans.push(Span {
        kind: DefinitionKind::Module,
        module_function: false,
        name: String::new(),
        enclosing_class: None,
        enclosing_class_name: None,
        parameters: Vec::new(),
        locals: BTreeSet::new(),
        lines: (1, root.end_pos().line() + 1),
        leaves: (0, leaves.len()),
    });
    let in_functions: Vec<u64> = (0..leaves.len())
        .map(|at| function_token(&leaves, at))
        .collect();
    let in_declarations: Vec<u64> = leaves.iter().map(declaration_token).collect();
    spans
        .into_iter()
        .filter_map(|span| {
            let (first, end) = span.leaves;
            let short = end - first < COMMIT_TOKENS;
            let tiny = end - first < SHORT_HELPER_TOKENS;
            if span.kind == DefinitionKind::Module
                || (short && !span.module_function)
                || end - first < SHORT_CLONE_TOKENS
                || (tiny && !calls_or_reads_attribute(&leaves, span.leaves))
            {
                return None;
            }
            let tokens = match span.kind {
                DefinitionKind::Function => &in_functions,
                DefinitionKind::Class | DefinitionKind::Module => &in_declarations,
            };
            let body = &tokens[first..end];
            let short_body =
                short.then(|| hash_of(bound_tokens(&leaves, span.leaves, &span.locals, tiny)));
            let runs: BTreeSet<u64> = if short {
                BTreeSet::new()
            } else {
                body.windows(RUN).map(hash_of).collect()
            };
            Some(Definition {
                kind: span.kind,
                name: span.name,
                enclosing_class: span.enclosing_class,
                enclosing_class_name: span.enclosing_class_name,
                parameters: span.parameters,
                lines: span.lines,
                short_body,
                tiny,
                runs: runs.into_iter().collect(),
            })
        })
        .collect()
}

/// How many values the sorted lists `a` and `b` share.
fn shared_count(a: &[u64], b: &[u64]) -> usize {
    let (mut at_a, mut at_b, mut shared) = (0, 0, 0);
    while at_a < a.len() && at_b < b.len() {
        match a[at_a].cmp(&b[at_b]) {
            std::cmp::Ordering::Less => at_a += 1,
            std::cmp::Ordering::Greater => at_b += 1,
            std::cmp::Ordering::Equal => {
                shared += 1;
                at_a += 1;
                at_b += 1;
            }
        }
    }
    shared
}

/// The smallest values of the runs under `SKETCH` different orders. Two definitions that share
/// most of their runs share most of these values.
fn sketch(runs: &[u64]) -> [u64; SKETCH] {
    let mut smallest = [u64::MAX; SKETCH];
    for run in runs {
        for (order, least) in smallest.iter_mut().enumerate() {
            *least = (*least).min(hash_of((order, run)));
        }
    }
    smallest
}

/// A definition by the index of its file and its index among the definitions of that file.
type At = (usize, usize);

/// Why two definitions are alike.
struct Likeness {
    /// The share of code they have in common, in percent.
    code: usize,
}

/// Whether `a` and `b` are same-named methods on different classes implementing one interface.
fn same_named_methods_of_different_classes(
    first: At,
    a: &Definition,
    other: At,
    b: &Definition,
) -> bool {
    a.kind == DefinitionKind::Function
        && b.kind == DefinitionKind::Function
        && a.name == b.name
        && matches!(
            (a.enclosing_class, b.enclosing_class),
            (Some(class_a), Some(class_b)) if (first.0, class_a) != (other.0, class_b)
        )
}

fn likeness(a: &Definition, b: &Definition) -> Option<Likeness> {
    if a.runs.is_empty() || b.runs.is_empty() {
        return None;
    }
    let shared = shared_count(&a.runs, &b.runs);
    let code = shared * 100 / (a.runs.len() + b.runs.len() - shared).max(1);
    (code >= ALIKE_PERCENT).then_some(Likeness { code })
}

/// The pairs of definitions worth comparing: those that share a band of their sketches or a
/// list of parameters.
fn candidate_pairs(files: &[(&str, &[Definition])], compared: &[At]) -> BTreeSet<(At, At)> {
    let mut groups: HashMap<u64, Vec<At>> = HashMap::new();
    for &(file, index) in compared {
        let definition = &files[file].1[index];
        if let Some(body) = definition.short_body {
            groups.entry(body).or_default().push((file, index));
            continue;
        }
        let values = sketch(&definition.runs);
        for (band, pair) in values.chunks(BAND).enumerate() {
            let key = hash_of((definition.kind, band, pair));
            groups.entry(key).or_default().push((file, index));
        }
        if definition.parameters.len() >= PARAMETERS {
            let key = hash_of((definition.kind, &definition.parameters));
            groups.entry(key).or_default().push((file, index));
        }
    }
    let mut pairs = BTreeSet::new();
    for group in groups.values().filter(|group| group.len() <= CROWD) {
        for (position, &first) in group.iter().enumerate() {
            for &other in &group[position + 1..] {
                pairs.insert((first.min(other), first.max(other)));
            }
        }
    }
    pairs
}

fn group_of(groups: &mut BTreeMap<At, At>, at: At) -> At {
    let parent = *groups.entry(at).or_insert(at);
    if parent == at {
        return at;
    }
    let root = group_of(groups, parent);
    groups.insert(at, root);
    root
}

/// The surveyed files, each with its path and its definitions.
struct Files<'f> {
    files: &'f [(&'f str, &'f [Definition])],
    /// The name of each file without its folder and ending, which names its module.
    stems: Vec<String>,
}

impl Files<'_> {
    fn definition(&self, (file, index): At) -> &Definition {
        &self.files[file].1[index]
    }

    fn name_of(&self, at: At) -> &str {
        let definition = self.definition(at);
        match definition.kind {
            DefinitionKind::Module => self.stems[at.0].as_str(),
            DefinitionKind::Function | DefinitionKind::Class => definition.name.as_str(),
        }
    }

    /// Whether `inner` lies inside `outer`, as a method lies inside its class.
    fn contains(&self, outer: At, inner: At) -> bool {
        let (a, b) = (self.definition(outer), self.definition(inner));
        outer.0 == inner.0 && outer != inner && a.lines.0 <= b.lines.0 && b.lines.1 <= a.lines.1
    }

    /// Computes look-alike pairs among `compared`, dropping pairs nested inside outer pairs.
    fn alike_pairs_for(&self, compared: &[At]) -> Vec<(At, At, Likeness)> {
        let mut alike: Vec<(At, At, Likeness)> =
            (candidate_pairs(self.files, compared).into_iter())
                .filter(|&(first, other)| {
                    !self.contains(first, other) && !self.contains(other, first)
                })
                .filter_map(|(first, other)| {
                    let (a, b) = (self.definition(first), self.definition(other));
                    if a.kind != b.kind {
                        return None;
                    }
                    if same_named_methods_of_different_classes(first, a, other, b) {
                        return None;
                    }
                    if let Some(body) = a.short_body {
                        let public = |d: &Definition| !d.name.starts_with('_');
                        let exported = !(a.tiny || b.tiny) || public(a) || public(b);
                        return (first.0 != other.0 && b.short_body == Some(body) && exported)
                            .then_some((first, other, Likeness { code: 100 }));
                    }
                    let found = likeness(a, b)?;
                    Some((first, other, found))
                })
                .collect();
        let outer: Vec<(At, At)> = (alike.iter())
            .filter(|(first, _, _)| self.definition(*first).kind != DefinitionKind::Function)
            .map(|&(first, other, _)| (first, other))
            .collect();
        alike.retain(|&(first, other, _)| {
            !outer.iter().any(|&(a, b)| {
                (self.contains(a, first) && self.contains(b, other))
                    || (self.contains(a, other) && self.contains(b, first))
            })
        });
        alike
    }
}

/// One pair of look-alike definitions paired with their likeness score.
type AlikePair = (At, At, Likeness);

/// Groups look-alike pairs into connected components, paired with each component's closest pair.
fn group_alike_pairs(alike: &[AlikePair]) -> Vec<(BTreeSet<At>, &AlikePair)> {
    let mut groups = BTreeMap::new();
    for &(first, other, _) in alike {
        let (a, b) = (group_of(&mut groups, first), group_of(&mut groups, other));
        groups.insert(a.max(b), a.min(b));
    }
    let mut members: BTreeMap<At, BTreeSet<At>> = BTreeMap::new();
    let mut closest: BTreeMap<At, &AlikePair> = BTreeMap::new();
    for pair in alike {
        let root = group_of(&mut groups, pair.0);
        members.entry(root).or_default().extend([pair.0, pair.1]);
        let best = closest.entry(root).or_insert(pair);
        if pair.2.code > best.2.code {
            *best = pair;
        }
    }
    members
        .into_iter()
        .map(|(root, set)| (set, closest[&root]))
        .collect()
}

/// One group of duplicated or near-duplicate definitions across one or more workspace files.
#[derive(Debug, Clone)]
pub(crate) struct WorkspaceClone {
    pub(crate) places: Vec<(String, usize)>,
    pub(crate) symbol: String,
    pub(crate) message: String,
}

/// Derives dotted Python module names for a relative file path (both full and `src/`-stripped).
fn module_names_for_path(path: &str) -> (String, Option<String>) {
    let norm = path.replace('\\', "/");
    let stripped = norm.trim_start_matches("./");
    let to_mod = |p: &str| {
        let no_ext = p
            .strip_suffix(".py")
            .or_else(|| p.strip_suffix(".pyi"))
            .unwrap_or(p);
        let no_init = no_ext.strip_suffix("/__init__").unwrap_or(no_ext);
        no_init.replace('/', ".")
    };
    let raw = to_mod(stripped);
    let without_src = stripped.strip_prefix("src/").map(to_mod);
    (raw, without_src)
}

/// Whether `selector` from `[tool.xpd.untangle].allowed-duplicates` matches the definition
/// `bare_name`, a method of `class_name` when that is set, in `shown_path`.
/// Supports bare names (`func`), class-qualified (`Class.method`), path-qualified
/// (`path/to/file.py::Class.method` or `path/to/file.py:func`), and module-qualified
/// (`pkg.mod:Class.method`, `pkg.mod:func`, `pkg.mod.Class.method`).
fn matches_allowed_selector(
    selector: &str,
    shown_path: &str,
    class_name: Option<&str>,
    bare_name: &str,
) -> bool {
    let class_qual = class_name.map(|cls| format!("{cls}.{bare_name}"));
    let path_norm = shown_path.replace('\\', "/");
    let path_trimmed = path_norm.trim_start_matches("./");
    let (raw_mod, src_mod) = module_names_for_path(shown_path);
    if let Some((loc, sym)) = selector
        .split_once("::")
        .or_else(|| selector.split_once(':'))
    {
        let loc_norm = loc.replace('\\', "/");
        let loc_trimmed = loc_norm.trim_start_matches("./");
        let loc_matches = loc_trimmed == path_trimmed
            || raw_mod == loc_trimmed
            || src_mod.as_deref() == Some(loc_trimmed);
        let sym_matches = if sym.contains('.') {
            class_qual.as_deref() == Some(sym)
        } else {
            bare_name == sym
        };
        return loc_matches && sym_matches;
    }
    if selector.contains('.') {
        if class_qual.as_deref() == Some(selector) {
            return true;
        }
        return [Some(raw_mod.as_str()), src_mod.as_deref()]
            .into_iter()
            .flatten()
            .any(|module| {
                selector
                    .strip_prefix(module)
                    .and_then(|rest| rest.strip_prefix('.'))
                    .is_some_and(|rest| rest == bare_name || class_qual.as_deref() == Some(rest))
            });
    }
    bare_name == selector
}

/// Whether `[tool.xpd.untangle].allowed-duplicates` lists two definitions together. Each is its
/// shown path, its enclosing class when it is a method, and its name. Shared with the pair
/// findings of `untangle/inline-exported-expression` (dynd/xpd#129).
pub(crate) fn pair_is_allowed_duplicate(
    (path_a, class_a, name_a): (&str, Option<&str>, &str),
    (path_b, class_b, name_b): (&str, Option<&str>, &str),
    allowed_duplicates: &[crate::settings::AllowedDuplicate],
) -> bool {
    allowed_duplicates.iter().any(|entry| {
        let mut match_a = Vec::new();
        let mut match_b = Vec::new();
        for (idx, selector) in entry.names.iter().enumerate() {
            if matches_allowed_selector(selector, path_a, class_a, name_a) {
                match_a.push(idx);
            }
            if matches_allowed_selector(selector, path_b, class_b, name_b) {
                match_b.push(idx);
            }
        }
        match_a.iter().any(|&ia| match_b.iter().any(|&ib| ia != ib))
    })
}

/// Whether a look-alike pair is explicitly allowed by `[tool.xpd.untangle].allowed-duplicates`.
/// Exact 100% duplicates are never exempted so copy-paste mistakes still fail.
fn clone_pair_is_allowed(
    surveyed: &Files<'_>,
    first: At,
    other: At,
    code: usize,
    allowed_duplicates: &[crate::settings::AllowedDuplicate],
) -> bool {
    let side = |at: At| {
        (
            surveyed.files[at.0].0,
            surveyed.definition(at).enclosing_class_name.as_deref(),
            surveyed.name_of(at),
        )
    };
    code < 100 && pair_is_allowed_duplicate(side(first), side(other), allowed_duplicates)
}

/// Runs the normalized AST clone detector across surveyed workspace files, honoring
/// `[tool.xpd.untangle].allowed-duplicates` for non-exact (<100%) mirror pairs.
pub(crate) fn workspace_duplicate_findings(
    files: &[(&str, &[Definition])],
    allowed_duplicates: &[crate::settings::AllowedDuplicate],
) -> Vec<WorkspaceClone> {
    let mut compared = Vec::new();
    for (file_idx, (_, defs)) in files.iter().enumerate() {
        for (def_idx, def) in defs.iter().enumerate() {
            if def.kind != DefinitionKind::Module {
                compared.push((file_idx, def_idx));
            }
        }
    }
    if compared.len() < 2 {
        return Vec::new();
    }
    let stems: Vec<String> = files
        .iter()
        .map(|(path, _)| {
            std::path::Path::new(path)
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or(path)
                .to_owned()
        })
        .collect();
    let surveyed = Files { files, stems };
    let mut alike = surveyed.alike_pairs_for(&compared);
    if !allowed_duplicates.is_empty() {
        alike.retain(|&(first, other, ref found)| {
            !clone_pair_is_allowed(&surveyed, first, other, found.code, allowed_duplicates)
        });
    }
    let mut findings = Vec::new();
    for (members, closest) in group_alike_pairs(&alike) {
        let mut ordered: Vec<At> = members.iter().copied().collect();
        ordered.sort_by(|&a, &b| {
            let def_a = surveyed.definition(a);
            let def_b = surveyed.definition(b);
            (files[a.0].0, def_a.lines.0, def_a.lines.1, &def_a.name).cmp(&(
                files[b.0].0,
                def_b.lines.0,
                def_b.lines.1,
                &def_b.name,
            ))
        });
        let Some(&first) = ordered.first() else {
            continue;
        };
        let kind = surveyed.definition(first).kind;
        let cross_file = ordered.iter().any(|&at| at.0 != first.0);
        let mut names: Vec<String> = ordered
            .iter()
            .take(NAMES_SHOWN)
            .map(|&at| {
                let name = surveyed.name_of(at);
                if cross_file {
                    format!("`{name}` (`{}`)", files[at.0].0)
                } else {
                    format!("`{name}`")
                }
            })
            .collect();
        if ordered.len() > NAMES_SHOWN {
            names.push(format!("{} more", ordered.len() - NAMES_SHOWN));
        }
        let places: Vec<(String, usize)> = ordered
            .iter()
            .map(|&at| (files[at.0].0.to_owned(), surveyed.definition(at).lines.0))
            .collect();
        let message = format!(
            "These {} {} share {}% normalized code ({}). Consolidate them into one canonical {} parameterized by what differs.",
            ordered.len(),
            kind.plural(),
            closest.2.code,
            names.join(", "),
            kind.singular(),
        );
        findings.push(WorkspaceClone {
            places,
            symbol: surveyed.name_of(first).to_owned(),
            message,
        });
    }
    findings.sort_by(|a, b| a.places.first().cmp(&b.places.first()));
    findings
}

#[cfg(test)]
#[path = "../tests/unit/short_clones.rs"]
mod short_clones_tests;
