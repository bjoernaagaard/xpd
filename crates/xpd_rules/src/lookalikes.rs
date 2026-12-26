//! Look-alikes: functions and classes that are no copy of one another and still do
//! much the same work. Two definitions are alike when most of their code is the same once the
//! names of variables and the values of literals are set aside, and more so when they also
//! share their parameters or the words of their names. A copy or a near copy has the same
//! structure, which `copy` and `near-copy` report. A look-alike may order its statements another
//! way, add a branch or leave one out.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};

use serde::{Deserialize, Serialize};

use xpd_python::query::{call_receiver, called_method_name, is_docstring};
use xpd_python::{PyNode, SynField, SynKind};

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

/// The first parameter of a method, which says nothing about its job.
const RECEIVERS: [&str; 3] = ["self", "cls", "this"];
/// Calls that change the type of a number and not its value.
const NUMERIC_COERCIONS: &[&str] = &[
    "array",
    "asanyarray",
    "asarray",
    "ascontiguousarray",
    "float",
];
const NUMERIC_COERCION_KEYWORDS: &[&str] = &["dtype", "copy", "order"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum DefinitionKind {
    Function,
    Class,
}

impl DefinitionKind {
    fn singular(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Class => "class",
        }
    }

    fn plural(self) -> &'static str {
        match self {
            Self::Function => "functions",
            Self::Class => "classes",
        }
    }
}

/// One function or class of a file, as far as look-alikes need it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Definition {
    kind: DefinitionKind,
    /// The name as the code writes it.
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
    kind: SynKind,
    role: LeafRole,
}

/// A definition before its tokens are known: what it is and where its tokens start and end.
struct Span<'t> {
    kind: DefinitionKind,
    module_function: bool,
    name: &'t str,
    enclosing: Enclosing<'t>,
    parameters: Vec<&'t str>,
    /// The parameters and local names of a function, bound by first use in short bodies.
    locals: BTreeSet<&'t str>,
    lines: (usize, usize),
    leaves: (usize, usize),
}

fn hash_of(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// The first name below `node`, which for a parameter is the name of the parameter.
fn first_name(node: PyNode<'_>) -> Option<&str> {
    (node.dfs())
        .find(|inner| inner.kind() == SynKind::Identifier)
        .map(PyNode::text)
}

fn parameters_of(node: PyNode<'_>) -> Vec<&str> {
    (node.field(SynField::Parameters).into_iter())
        .flat_map(PyNode::named_children)
        .filter_map(first_name)
        .filter(|name| !RECEIVERS.contains(name))
        .collect()
}

/// Whether a leaf is formatting-only punctuation that a formatter may add or remove without
/// changing syntax meaning (a trailing comma or grouping parentheses around a tuple/expression).
fn is_formatting_punctuation(node: PyNode<'_>) -> bool {
    match node.kind() {
        SynKind::TokenComma => (node.next_all())
            .find(|sibling| sibling.kind() != SynKind::Comment)
            .is_some_and(|sibling| {
                matches!(
                    sibling.kind(),
                    SynKind::TokenRightParen
                        | SynKind::TokenRightBracket
                        | SynKind::TokenRightBrace
                )
            }),
        SynKind::TokenLeftParen | SynKind::TokenRightParen => node.parent().is_some_and(|parent| {
            matches!(
                parent.kind(),
                SynKind::Tuple | SynKind::ParenthesizedExpression
            )
        }),
        _ => false,
    }
}

/// Returns the single parameter identifier wrapped by a simple coercion call such as
/// `np.asarray(price, dtype=np.float64)` or `float(x)`.
fn coerced_param_arg<'t>(call: PyNode<'t>, params: &[&str]) -> Option<PyNode<'t>> {
    if call.kind() != SynKind::Call || params.is_empty() {
        return None;
    }
    let callee = called_method_name(call)?;
    if !COERCION_CALLS.contains(&callee) {
        return None;
    }
    let args = call.field(SynField::Arguments)?;
    let mut positional = args
        .named_children()
        .filter(|arg| arg.kind() != SynKind::KeywordArgument);
    let first = positional.next()?;
    if positional.next().is_some() || first.kind() != SynKind::Identifier {
        return None;
    }
    params.contains(&first.text()).then_some(first)
}

/// The argument of a wrapper that keeps the number: `np.asarray(x, dtype=...)`, `float(x)` and
/// the like, or `x.item()`.
fn inside_numeric_wrapper(call: PyNode<'_>) -> Option<PyNode<'_>> {
    if call.kind() != SynKind::Call {
        return None;
    }
    let arguments = call
        .field(SynField::Arguments)
        .filter(|list| list.kind() == SynKind::ArgumentList)?;
    let (keywords, positional): (Vec<_>, Vec<_>) = (arguments.named_children())
        .filter(|given| given.kind() != SynKind::Comment)
        .partition(|given| given.kind() == SynKind::KeywordArgument);
    let name = called_method_name(call)?;
    match positional.as_slice() {
        [] if keywords.is_empty() && name == "item" => call_receiver(call),
        [only]
            if !matches!(only.kind(), SynKind::ListSplat | SynKind::DictionarySplat)
                && NUMERIC_COERCIONS.contains(&name)
                && (keywords.iter()).all(|given| {
                    (given.field(SynField::Name))
                        .is_some_and(|key| NUMERIC_COERCION_KEYWORDS.contains(&key.text()))
                }) =>
        {
            Some(*only)
        }
        _ => None,
    }
}

/// Whether `node` is a standalone parameter coercion statement (`p = np.asarray(price, ...)`).
fn is_param_coercion_stmt(node: PyNode<'_>, params: &[&str]) -> bool {
    if node.kind() != SynKind::ExpressionStatement || params.is_empty() {
        return false;
    }
    let Some(assign) = node
        .named_children()
        .next()
        .filter(|n| n.kind() == SynKind::Assignment)
    else {
        return false;
    };
    assign
        .field(SynField::Left)
        .is_some_and(|left| left.kind() == SynKind::Identifier)
        && assign
            .field(SynField::Right)
            .is_some_and(|right| coerced_param_arg(right, params).is_some())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LiteralMode {
    Normalize,
    PreserveFormula,
}

#[derive(Default)]
struct SpanWalk<'t> {
    leaves: Vec<Leaf<'t>>,
    spans: Vec<Span<'t>>,
}

fn leaf_role(leaf: PyNode<'_>, literal_mode: LiteralMode) -> LeafRole {
    match leaf.kind() {
        SynKind::StringStart | SynKind::StringContent | SynKind::StringEnd | SynKind::String => {
            match literal_mode {
                LiteralMode::PreserveFormula => LeafRole::FormulaString,
                LiteralMode::Normalize => LeafRole::StringLiteral,
            }
        }
        SynKind::Integer | SynKind::Float => LeafRole::NumericLiteral,
        SynKind::Identifier => {
            let is_keyword = leaf.is_field(SynField::Name)
                && (leaf.parent()).is_some_and(|parent| parent.kind() == SynKind::KeywordArgument);
            if is_keyword {
                LeafRole::KeywordName
            } else {
                LeafRole::Name
            }
        }
        _ => LeafRole::Other,
    }
}

/// The class around the code that a [`SpanWalk`] visits: its lines and its name.
type Enclosing<'t> = Option<((usize, usize), &'t str)>;

impl<'t> SpanWalk<'t> {
    fn visit(
        &mut self,
        node: PyNode<'t>,
        enclosing: Enclosing<'t>,
        params: &[&str],
        literal_mode: LiteralMode,
    ) {
        if is_docstring(node)
            || node.kind() == SynKind::Type
            || is_param_coercion_stmt(node, params)
        {
            return;
        }
        if let Some(inner) =
            coerced_param_arg(node, params).or_else(|| inside_numeric_wrapper(node))
        {
            self.visit(inner, enclosing, params, literal_mode);
            return;
        }
        if node.is_leaf() {
            if node.kind() != SynKind::Comment && !is_formatting_punctuation(node) {
                self.leaves.push(Leaf {
                    text: node.text(),
                    kind: node.kind(),
                    role: leaf_role(node, literal_mode),
                });
            }
            return;
        }
        match node.kind() {
            SynKind::FunctionDefinition => self.function(node, enclosing, literal_mode),
            SynKind::ClassDefinition => self.class(node, params, literal_mode),
            SynKind::Call
                if called_method_name(node).is_some_and(|name| FORMULA_CALLS.contains(&name)) =>
            {
                for child in node.children() {
                    let mode = if child.is_field(SynField::Arguments) {
                        LiteralMode::PreserveFormula
                    } else {
                        literal_mode
                    };
                    self.visit(child, enclosing, params, mode);
                }
            }
            _ => {
                for child in node.children() {
                    self.visit(child, enclosing, params, literal_mode);
                }
            }
        }
    }

    fn function(&mut self, node: PyNode<'t>, enclosing: Enclosing<'t>, literal_mode: LiteralMode) {
        let parameters = parameters_of(node);
        let first = self.leaves.len();
        let mut body = None;
        for child in node.children() {
            let start = self.leaves.len();
            self.visit(child, None, &parameters, literal_mode);
            if child.is_field(SynField::Body) {
                body = Some((start, self.leaves.len()));
            }
        }
        let Some(name) = node.field(SynField::Name) else {
            return;
        };
        self.spans.push(Span {
            kind: DefinitionKind::Function,
            module_function: (node.parent()).is_some_and(|above| above.kind() == SynKind::Module),
            name: name.text(),
            enclosing,
            locals: locals_of(node, &parameters),
            parameters,
            lines: (node.line(), node.end_line()),
            leaves: body.unwrap_or((first, self.leaves.len())),
        });
    }

    fn class(&mut self, node: PyNode<'t>, params: &[&str], literal_mode: LiteralMode) {
        let lines = (node.line(), node.end_line());
        let name = node.field(SynField::Name).map(PyNode::text);
        let first = self.leaves.len();
        for child in node.children() {
            self.visit(child, name.map(|name| (lines, name)), params, literal_mode);
        }
        let Some(name) = name else {
            return;
        };
        self.spans.push(Span {
            kind: DefinitionKind::Class,
            module_function: false,
            name,
            enclosing: None,
            locals: BTreeSet::new(),
            parameters: parameters_of(node),
            lines,
            leaves: (first, self.leaves.len()),
        });
    }
}

/// The number that stands for `kind` in a run. The numbers decide which pairs of definitions
/// [`sketch`] offers for a comparison, so another number can hide or add a finding.
fn kind_number(kind: SynKind) -> u16 {
    match kind {
        SynKind::Identifier => 1,
        SynKind::Integer => 93,
        SynKind::Float => 94,
        SynKind::StringStart => 104,
        SynKind::StringEnd => 107,
        SynKind::StringContent => 232,
        _ => 0,
    }
}

/// What `leaves[at]` contributes to a run of a function. Called names, attributes, keyword
/// argument names and numeric constants keep their text because
/// they define the API or formula; local variable names and non-formula string literals count by
/// their syntax kind alone.
fn function_token(leaves: &[Leaf<'_>], at: usize) -> u64 {
    let leaf = &leaves[at];
    match leaf.role {
        LeafRole::StringLiteral => hash_of(kind_number(leaf.kind)),
        LeafRole::Name if is_plain_name(leaves, at) => hash_of(kind_number(leaf.kind)),
        _ => hash_of(leaf.text),
    }
}

/// Whether `leaves[at]` is a name that is neither called nor read as an attribute.
fn is_plain_name(leaves: &[Leaf<'_>], at: usize) -> bool {
    let declared = at > 0 && leaves[at - 1].text == "def";
    let called = !declared && leaves.get(at + 1).is_some_and(|next| next.text == "(");
    let attribute = at > 0 && leaves[at - 1].text == ".";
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
    locals: &BTreeSet<&str>,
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
fn locals_of<'t>(function: PyNode<'t>, parameters: &[&'t str]) -> BTreeSet<&'t str> {
    fn targets<'t>(node: PyNode<'t>, out: &mut BTreeSet<&'t str>) {
        match node.kind() {
            SynKind::Identifier => {
                out.insert(node.text());
            }
            SynKind::PatternList
            | SynKind::TuplePattern
            | SynKind::ListPattern
            | SynKind::Tuple
            | SynKind::List
            | SynKind::ListSplatPattern
            | SynKind::ParenthesizedExpression
            | SynKind::AsPatternTarget => {
                for child in node.named_children() {
                    targets(child, out);
                }
            }
            _ => {}
        }
    }
    fn walk<'t>(node: PyNode<'t>, out: &mut BTreeSet<&'t str>) {
        for child in node.children() {
            let bound = match child.kind() {
                SynKind::FunctionDefinition | SynKind::ClassDefinition => continue,
                SynKind::Assignment
                | SynKind::AugmentedAssignment
                | SynKind::ForStatement
                | SynKind::ForInClause => child.field(SynField::Left),
                SynKind::NamedExpression => child.field(SynField::Name),
                SynKind::AsPatternTarget => Some(child),
                SynKind::Identifier => (child.prev())
                    .is_some_and(|before| before.kind() == SynKind::TokenAs)
                    .then_some(child),
                _ => None,
            };
            if let Some(bound) = bound {
                targets(bound, out);
            }
            walk(child, out);
        }
    }
    let mut out: BTreeSet<&str> = parameters.iter().copied().collect();
    if let Some(body) = function.field(SynField::Body) {
        walk(body, &mut out);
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

/// What `leaf` contributes to a run of a class. Every name keeps its text, because
/// two classes that declare other fields are other classes, however alike their layout is.
fn declaration_token(leaf: &Leaf<'_>) -> u64 {
    match leaf.role {
        LeafRole::StringLiteral | LeafRole::FormulaString | LeafRole::NumericLiteral => {
            hash_of(kind_number(leaf.kind))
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

/// The functions and classes of the file `root` that are long enough to compare. None for a file
/// that a tool wrote.
pub fn definitions(root: PyNode<'_>) -> Vec<Definition> {
    if is_marked_generated(root.text()) {
        return Vec::new();
    }
    let mut walk = SpanWalk::default();
    walk.visit(root, None, &[], LiteralMode::Normalize);
    let SpanWalk { leaves, spans } = walk;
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
            if (short && !span.module_function)
                || end - first < SHORT_CLONE_TOKENS
                || (tiny && !calls_or_reads_attribute(&leaves, span.leaves))
            {
                return None;
            }
            let tokens = match span.kind {
                DefinitionKind::Function => &in_functions,
                DefinitionKind::Class => &in_declarations,
            };
            let short_body =
                short.then(|| hash_of(bound_tokens(&leaves, span.leaves, &span.locals, tiny)));
            let runs: BTreeSet<u64> = if short {
                BTreeSet::new()
            } else {
                tokens[first..end].windows(RUN).map(hash_of).collect()
            };
            Some(Definition {
                kind: span.kind,
                name: span.name.to_owned(),
                enclosing_class: span.enclosing.map(|(lines, _)| lines),
                enclosing_class_name: span.enclosing.map(|(_, name)| name.to_owned()),
                parameters: span.parameters.into_iter().map(str::to_owned).collect(),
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
}

impl Files<'_> {
    fn definition(&self, (file, index): At) -> &Definition {
        &self.files[file].1[index]
    }

    fn name_of(&self, at: At) -> &str {
        &self.definition(at).name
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
pub struct WorkspaceClone {
    pub places: Vec<(String, usize)>,
    pub symbol: String,
    pub message: String,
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
pub fn pair_is_allowed_duplicate(
    (path_a, class_a, name_a): (&str, Option<&str>, &str),
    (path_b, class_b, name_b): (&str, Option<&str>, &str),
    allowed_duplicates: &[&BTreeSet<String>],
) -> bool {
    allowed_duplicates.iter().any(|entry| {
        let mut match_a = Vec::new();
        let mut match_b = Vec::new();
        for (idx, selector) in entry.iter().enumerate() {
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
    allowed_duplicates: &[&BTreeSet<String>],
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
pub fn workspace_duplicate_findings(
    files: &[(&str, &[Definition])],
    allowed_duplicates: &[&BTreeSet<String>],
) -> Vec<WorkspaceClone> {
    let compared: Vec<At> = (files.iter().enumerate())
        .flat_map(|(file, (_, definitions))| (0..definitions.len()).map(move |index| (file, index)))
        .collect();
    if compared.len() < 2 {
        return Vec::new();
    }
    let surveyed = Files { files };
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
