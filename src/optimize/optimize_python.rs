//! The work that Python code does again or for nothing, read from the syntax of one file at a
//! time, including repeated calls and matrices built only to reduce them.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::ledger::python_ast::{called_method_name, imports_of, root_name};
use crate::source;
use crate::syntax::{Node, Root};

use super::Kind;

/// How many characters of code the evidence quotes.
const QUOTED_CHARS: usize = 60;

/// Calls that cost nothing worth saving, or that build a value each caller changes on its own.
const CHEAP: &[&str] = &[
    "abs",
    "bool",
    "callable",
    "cast",
    "decode",
    "dict",
    "encode",
    "endswith",
    "enumerate",
    "filter",
    "float",
    "format",
    "frozenset",
    "get",
    "getattr",
    "hasattr",
    "id",
    "int",
    "isinstance",
    "issubclass",
    "items",
    "keys",
    "len",
    "list",
    "lower",
    "lstrip",
    "map",
    "max",
    "min",
    "range",
    "repr",
    "reversed",
    "round",
    "rstrip",
    "set",
    "startswith",
    "str",
    "strip",
    "super",
    "tuple",
    "type",
    "upper",
    "values",
    "zip",
];

/// Calls whose result differs from one call to the next, or that are made for their effect.
const IMPURE: &[&str] = &[
    "acquire",
    "add",
    "append",
    "call",
    "check_call",
    "check_output",
    "chisquare",
    "choice",
    "clear",
    "close",
    "commit",
    "connect",
    "copy",
    "critical",
    "debug",
    "deepcopy",
    "delete",
    "dirichlet",
    "emit",
    "error",
    "exception",
    "execute",
    "executemany",
    "exponential",
    "extend",
    "fetch",
    "flush",
    "geometric",
    "get_event_loop",
    "gumbel",
    "hypergeometric",
    "info",
    "input",
    "insert",
    "integers",
    "iter",
    "laplace",
    "log",
    "logistic",
    "lognormal",
    "logseries",
    "monotonic",
    "multinomial",
    "multivariate_hypergeometric",
    "multivariate_normal",
    "negative_binomial",
    "next",
    "noncentral_chisquare",
    "noncentral_f",
    "normal",
    "now",
    "open",
    "pareto",
    "perf_counter",
    "permutation",
    "permuted",
    "poisson",
    "pop",
    "popleft",
    "post",
    "print",
    "put",
    "rand",
    "randint",
    "randn",
    "random",
    "random_sample",
    "rayleigh",
    "read",
    "readline",
    "recv",
    "release",
    "remove",
    "request",
    "run",
    "sample",
    "seed",
    "send",
    "setdefault",
    "shuffle",
    "sleep",
    "sort",
    "standard_cauchy",
    "standard_exponential",
    "standard_gamma",
    "standard_normal",
    "standard_t",
    "start",
    "submit",
    "system",
    "time",
    "today",
    "triangular",
    "uniform",
    "update",
    "urlopen",
    "uuid4",
    "vonmises",
    "wait",
    "wald",
    "warn",
    "warning",
    "weibull",
    "write",
    "zipf",
];

/// Constructors or factories whose return value is a stateful random generator.
const RNG_FACTORIES: &[&str] = &[
    "Generator",
    "MT19937",
    "PCG64",
    "PCG64DXSM",
    "Philox",
    "Random",
    "RandomState",
    "SFC64",
    "SeedSequence",
    "SystemRandom",
    "default_rng",
];

/// Calls that give each caller a new value to fill.
const FRESH: &[&str] = &[
    "DataFrame",
    "Series",
    "array",
    "defaultdict",
    "deque",
    "empty",
    "empty_like",
    "full",
    "full_like",
    "ones",
    "ones_like",
    "zeros",
    "zeros_like",
];

/// Calls that reduce an array along an axis.
const REDUCERS: &[&str] = &[
    "all",
    "any",
    "argmax",
    "argmin",
    "average",
    "count_nonzero",
    "logsumexp",
    "max",
    "mean",
    "median",
    "min",
    "nanmax",
    "nanmean",
    "nanmin",
    "nansum",
    "prod",
    "std",
    "sum",
    "var",
];

/// Calls that contract an array with another, like matrix multiplication.
const CONTRACTORS: &[&str] = &["dot", "einsum", "matmul", "tensordot"];

/// Calls that return a boolean mask over an array or frame.
const MASK_CALLS: &[&str] = &[
    "between",
    "contains",
    "duplicated",
    "endswith",
    "fullmatch",
    "isfinite",
    "isin",
    "isinf",
    "isna",
    "isnan",
    "isnull",
    "match",
    "notna",
    "notnull",
    "startswith",
];

/// Fewest elements in a list literal inside a loop before membership testing is worth a set.
const LINEAR_LIST_LEN: usize = 4;

/// A finding that one file holds on its own.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Local {
    pub(super) kind: Kind,
    /// The lines of its places, the first of them first.
    pub(super) lines: Vec<usize>,
    /// What it is about, without a line, so that it has the same key at another commit.
    pub(super) key: String,
    pub(super) evidence: String,
    pub(super) weight: usize,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub(super) struct Facts {
    pub(super) local: Vec<Local>,
    pub(super) functions: Vec<(String, usize, usize)>,
}

fn line(node: &Node<'_>) -> usize {
    node.start_pos().line() + 1
}

/// The text of `node` on one line.
fn one_line(node: &Node<'_>) -> String {
    node.text().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `text` cut to the length the evidence quotes.
fn quoted(text: &str) -> String {
    crate::output::truncate_chars(text, QUOTED_CHARS, "…")
}

/// `lines` as the evidence names them: `line 12`, `lines 12 and 15`, or `lines 12, 15 and 20`.
fn listed(lines: &[usize]) -> String {
    let distinct: BTreeSet<usize> = lines.iter().copied().collect();
    let text: Vec<String> = distinct.iter().map(usize::to_string).collect();
    match text.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("lines {} and {last}", rest.join(", ")),
        _ => format!("line {}", text.join("")),
    }
}

/// The nodes below `node` that run in its own scope, without the bodies of the functions,
/// classes and lambdas inside it.
fn scope<'t>(node: &Node<'t>, nodes: &mut Vec<Node<'t>>) {
    for child in node.children() {
        if matches!(
            child.kind().as_ref(),
            "function_definition" | "class_definition" | "lambda"
        ) {
            continue;
        }
        nodes.push(child.clone());
        scope(&child, nodes);
    }
}

/// The names that `target`, the left side of an assignment or a loop, binds or changes.
fn targets(target: &Node<'_>, names: &mut Vec<String>) {
    match target.kind().as_ref() {
        "identifier" | "attribute" | "subscript" => names.extend(root_name(target)),
        _ => {
            for child in target.children() {
                targets(&child, names);
            }
        }
    }
}

/// The names that `node` changes when it runs, apart from the ones it only reads.
fn writes(node: &Node<'_>) -> Vec<String> {
    let mut names = Vec::new();
    match node.kind().as_ref() {
        "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => {
            if let Some(left) = node.field("left") {
                targets(&left, &mut names);
            }
        }
        "named_expression" => names.extend(node.field("name").and_then(|name| root_name(&name))),
        "as_pattern" => {
            if let Some(alias) = node.field("alias") {
                targets(&alias, &mut names);
            }
        }
        "delete_statement" | "global_statement" | "nonlocal_statement" => {
            for child in node.children() {
                targets(&child, &mut names);
            }
        }
        "import_statement" | "import_from_statement" => {
            for (bound, _) in imports_of(node) {
                names.push(bound);
            }
        }
        "expression_statement" => {
            let called = node.child(0).filter(|call| call.kind() == "call");
            let object = called
                .and_then(|call| call.field("function"))
                .filter(|function| function.kind() == "attribute");
            names.extend(object.and_then(|function| root_name(&function)));
        }
        "call" => {
            let changes =
                called_method_name(node).is_some_and(|name| IMPURE.contains(&name.as_str()));
            let object = (node.field("function")).filter(|function| function.kind() == "attribute");
            if changes {
                names.extend(object.and_then(|function| root_name(&function)));
            }
        }
        _ => {}
    }
    names
}

/// The names that `node` reads: each identifier in it that is not the name of an attribute or
/// of a keyword argument.
fn reads(node: &Node<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    for inner in node.dfs().filter(|inner| inner.kind() == "identifier") {
        let Some(parent) = inner.parent() else {
            continue;
        };
        let field = |name: &str| {
            parent
                .field(name)
                .is_some_and(|held| held.range() == inner.range())
        };
        let label = match parent.kind().as_ref() {
            "attribute" => field("attribute"),
            "keyword_argument" => field("name"),
            _ => false,
        };
        if !label {
            names.insert(inner.text().into_owned());
        }
    }
    names
}

/// Whether `call` is worth computing once: it is no cheap built-in, it builds no object for its
/// caller, as a class does, and its name does not say that its result changes from one call to
/// the next.
fn pure(call: &Node<'_>) -> bool {
    let Some(name) = called_method_name(call) else {
        return false;
    };
    let written = call
        .field("function")
        .map_or_else(String::new, |function| function.text().to_lowercase());
    !CHEAP.contains(&name.as_str())
        && !IMPURE.contains(&name.as_str())
        && !FRESH.contains(&name.as_str())
        && !name.starts_with("__")
        && !name.starts_with(char::is_uppercase)
        && ![
            "random",
            "rng",
            "uuid",
            "mock",
            "logger",
            "logging",
            "subprocess",
            "requests",
            "httpx",
            "socket",
            "cursor",
            "session",
            "client",
        ]
        .iter()
        .any(|word| written.contains(word))
        && call.parent().is_none_or(|parent| parent.kind() != "await")
        && !call
            .ancestors()
            .any(|above| above.kind().as_ref() == "raise_statement")
}

/// Whether a block node unconditionally terminates control flow on its last statement.
fn block_terminates(block: &Node<'_>) -> bool {
    let Some(last) = block.children().filter(Node::is_named).last() else {
        return false;
    };
    matches!(
        last.kind().as_ref(),
        "return_statement" | "raise_statement" | "break_statement" | "continue_statement"
    )
}

/// Byte ranges of enclosing branch arms around `node` (below `function`) that unconditionally
/// terminate, so no statement outside those ranges can execute after `node`.
fn terminating_arm_ranges(node: &Node<'_>, function: &Node<'_>) -> Vec<std::ops::Range<usize>> {
    let mut ranges = Vec::new();
    let mut below = node.clone();
    for above in node.ancestors() {
        if above.range() == function.range() {
            break;
        }
        let is_branch_body = match above.kind().as_ref() {
            "if_statement" => above
                .field("consequence")
                .is_some_and(|body| body.range() == below.range()),
            "elif_clause"
            | "else_clause"
            | "case_clause"
            | "except_clause"
            | "except_group_clause" => {
                above
                    .field("consequence")
                    .or_else(|| above.field("body"))
                    .is_some_and(|body| body.range() == below.range())
                    || below.kind().as_ref() == "block"
            }
            _ => false,
        };
        if is_branch_body && block_terminates(&below) {
            ranges.push(below.range());
        }
        below = above;
    }
    ranges
}

/// The arm of a `try` statement's body. A node in it may raise before it gives a value, so a
/// later node outside that `try` statement can run without the earlier one having finished.
const TRY_BODY: usize = usize::MAX;

/// The arms of the branches around `node` and below `function`, each with the place of its
/// statement. A node in the condition of a branch is in none of its arms.
fn arms(node: &Node<'_>, function: &Node<'_>) -> Vec<(usize, usize)> {
    let mut arms = Vec::new();
    let mut below = node.clone();
    for above in node.ancestors() {
        if above.range() == function.range() {
            break;
        }
        let inside =
            |field: &str| (above.field(field)).is_some_and(|held| held.range() == below.range());
        let arm = match above.kind().as_ref() {
            "if_statement" if inside("consequence") => Some((above.range().start, 0)),
            "try_statement" if inside("body") => Some((above.range().start, TRY_BODY)),
            "elif_clause"
            | "else_clause"
            | "case_clause"
            | "except_clause"
            | "except_group_clause"
                if !inside("condition") =>
            {
                let statement = above
                    .parent()
                    .map_or(0, |statement| statement.range().start);
                Some((statement, above.range().start))
            }
            "conditional_expression" => {
                let at = (above.children()).position(|child| child.range() == below.range());
                at.filter(|at| *at != 2).map(|at| (above.range().start, at))
            }
            _ => None,
        };
        arms.extend(arm);
        below = above;
    }
    arms
}

/// Whether two nodes are in different arms of one branch, the earlier node lies in the body of
/// a `try` statement that does not hold the later node, or the earlier node lies inside an
/// unconditionally terminating branch arm that does not contain the later node.
fn exclusive(
    a_arms: &[(usize, usize)],
    a_term: &[std::ops::Range<usize>],
    b_arms: &[(usize, usize)],
    b_range: std::ops::Range<usize>,
) -> bool {
    let sibling_arm = (a_arms.iter()).any(|(statement, arm)| {
        b_arms
            .iter()
            .any(|(other, taken)| statement == other && arm != taken)
    });
    let may_have_raised = (a_arms.iter())
        .filter(|(_, arm)| *arm == TRY_BODY)
        .any(|(statement, _)| !b_arms.iter().any(|(other, _)| other == statement));
    if sibling_arm || may_have_raised {
        return true;
    }
    a_term
        .iter()
        .any(|arm_range| b_range.start >= arm_range.end || b_range.end <= arm_range.start)
}

/// Whether `node` is on the left side of an assignment, loop target or delete statement.
fn is_lhs(node: &Node<'_>) -> bool {
    let mut child = node.clone();
    for above in node.ancestors() {
        match above.kind().as_ref() {
            "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => {
                if above
                    .field("left")
                    .is_some_and(|left| left.range() == child.range())
                {
                    return true;
                }
                return false;
            }
            "delete_statement" => return true,
            "pattern_list" | "tuple_pattern" | "list_pattern" | "parenthesized_expression" => {
                child = above;
            }
            _ => return false,
        }
    }
    false
}

/// Whether `node` builds a boolean mask over an array, series or frame.
fn is_mask_expr(node: &Node<'_>) -> bool {
    match node.kind().as_ref() {
        "comparison_operator" | "boolean_operator" | "not_operator" => true,
        "binary_operator" => node
            .field("operator")
            .is_some_and(|op| matches!(op.text().as_ref(), "&" | "|" | "^")),
        "unary_operator" => node
            .field("operator")
            .is_some_and(|op| op.text().as_ref() == "~"),
        "parenthesized_expression" => node
            .children()
            .find(Node::is_named)
            .is_some_and(|inner| is_mask_expr(&inner)),
        "call" => called_method_name(node).is_some_and(|name| MASK_CALLS.contains(&name.as_str())),
        _ => false,
    }
}

/// Whether `node` allocates a Python list value.
fn is_list_expr(node: &Node<'_>) -> bool {
    match node.kind().as_ref() {
        "list" | "list_comprehension" => true,
        "call" => {
            called_method_name(node).is_some_and(|name| matches!(name.as_str(), "list" | "tolist"))
        }
        _ => false,
    }
}

/// Whether a nested function parameter subtree binds `names`.
fn parameter_names(params: &Node<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    for child in params.children() {
        match child.kind().as_ref() {
            "identifier" => {
                names.insert(child.text().into_owned());
            }
            "default_parameter" | "typed_default_parameter" => {
                if let Some(name) = child.field("name") {
                    names.insert(name.text().into_owned());
                }
            }
            "typed_parameter" | "list_splat_pattern" | "dictionary_splat_pattern" => {
                if let Some(ident) = child.children().find(|n| n.kind() == "identifier") {
                    names.insert(ident.text().into_owned());
                }
            }
            _ => {}
        }
    }
    names
}

/// Whether a nested function mutates outer state (`nonlocal`, `global`, captured writes) or yields.
fn nested_def_is_impure(def: &Node<'_>) -> bool {
    let Some(body) = def.field("body") else {
        return false;
    };
    let mut local_bound = def
        .field("parameters")
        .map_or_else(HashSet::new, |params| parameter_names(&params));
    let mut inner = Vec::new();
    scope(&body, &mut inner);
    for node in &inner {
        match node.kind().as_ref() {
            "nonlocal_statement" | "global_statement" | "yield" => return true,
            "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => {
                if let Some(left) = node.field("left") {
                    if left.kind() == "identifier" {
                        if node.kind() == "assignment"
                            || node.kind() == "for_statement"
                            || node.kind() == "for_in_clause"
                        {
                            local_bound.insert(left.text().into_owned());
                        }
                    } else if matches!(left.kind().as_ref(), "attribute" | "subscript")
                        && root_name(&left).is_some_and(|name| !local_bound.contains(&name))
                    {
                        return true;
                    } else {
                        let mut bound = Vec::new();
                        targets(&left, &mut bound);
                        local_bound.extend(bound);
                    }
                }
            }
            "import_statement" | "import_from_statement" => {
                for (bound, _) in imports_of(node) {
                    local_bound.insert(bound);
                }
            }
            "expression_statement" | "call" => {
                for written in writes(node) {
                    if !local_bound.contains(&written) {
                        return true;
                    }
                }
            }
            _ => {}
        }
    }
    false
}

/// Names of nested functions defined in `body` that mutate outer state or yield.
fn impure_nested_defs(body: &Node<'_>) -> HashSet<String> {
    let mut impure = HashSet::new();
    let mut stack = vec![body.clone()];
    while let Some(node) = stack.pop() {
        for child in node.children() {
            match child.kind().as_ref() {
                "function_definition" => {
                    if nested_def_is_impure(&child)
                        && let Some(name) = child.field("name")
                    {
                        impure.insert(name.text().into_owned());
                    }
                }
                "class_definition" | "lambda" => {}
                _ => stack.push(child),
            }
        }
    }
    impure
}

/// Whether `rhs` constructs or propagates a stateful random generator.
fn is_rng_expr(rhs: &Node<'_>, rng_vars: &HashSet<String>) -> bool {
    rhs.dfs().any(|inner| match inner.kind().as_ref() {
        "call" => {
            called_method_name(&inner).is_some_and(|name| RNG_FACTORIES.contains(&name.as_str()))
        }
        "identifier" => {
            let text = inner.text();
            let lower = text.to_lowercase();
            rng_vars.contains(text.as_ref()) || lower.contains("rng") || lower.contains("random")
        }
        _ => false,
    })
}

/// Constant literal value parsed from a guard condition for disjoint-branch comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
enum GuardValue {
    Str(String),
    Int(i128),
    Bool(bool),
    None,
}

/// Simple guard predicate extracted from an `if`/`elif` condition.
#[derive(Debug, Clone)]
enum GuardPred {
    Eq(GuardValue),
    Ne(GuardValue),
    In(Vec<GuardValue>),
}

/// One active guard fact constraining `var` on paths through an `if`/`elif` body.
#[derive(Debug, Clone)]
struct GuardFact {
    var: String,
    root: String,
    guard_line: usize,
    pred: GuardPred,
}

/// Unwraps parentheses around `node`.
fn unwrap_parens(node: Node<'_>) -> Node<'_> {
    let mut cur = node;
    while cur.kind() == "parenthesized_expression" {
        let Some(inner) = cur.children().find(Node::is_named) else {
            break;
        };
        cur = inner;
    }
    cur
}

/// Parses a plain Python literal node into a `GuardValue`.
fn parse_guard_literal(node: &Node<'_>) -> Option<GuardValue> {
    let node = unwrap_parens(node.clone());
    match node.kind().as_ref() {
        "none" => Some(GuardValue::None),
        "true" => Some(GuardValue::Bool(true)),
        "false" => Some(GuardValue::Bool(false)),
        "integer" => {
            let cleaned: String = node.text().chars().filter(|c| *c != '_').collect();
            cleaned.parse::<i128>().ok().map(GuardValue::Int)
        }
        "unary_operator" => {
            let op = node.field("operator")?.text();
            let arg = node.field("argument")?;
            if op.as_ref() == "-" && arg.kind() == "integer" {
                let cleaned: String = arg.text().chars().filter(|c| *c != '_').collect();
                cleaned.parse::<i128>().ok().map(|v| GuardValue::Int(-v))
            } else {
                None
            }
        }
        "string" => {
            if node.dfs().any(|inner| inner.kind() == "interpolation") {
                return None;
            }
            let raw = node.text();
            let trimmed = raw.trim_start_matches(['r', 'R', 'u', 'U']);
            for quote in ["\"\"\"", "'''", "\"", "'"] {
                if let Some(inner) = trimmed
                    .strip_prefix(quote)
                    .and_then(|rest| rest.strip_suffix(quote))
                {
                    return Some(GuardValue::Str(inner.to_owned()));
                }
            }
            None
        }
        _ => None,
    }
}

/// Parses a literal container (`{"a", "b"}`, `("a", "b")`, `["a", "b"]`) for an `in` guard.
fn parse_guard_literals(node: &Node<'_>) -> Option<Vec<GuardValue>> {
    let node = unwrap_parens(node.clone());
    if !matches!(node.kind().as_ref(), "set" | "tuple" | "list") {
        return None;
    }
    let mut values = Vec::new();
    for child in node.children().filter(Node::is_named) {
        values.push(parse_guard_literal(&child)?);
    }
    (!values.is_empty()).then_some(values)
}

/// Extracts `(full_name, root_identifier)` when `node` is a plain identifier or dotted attribute.
fn guard_var(node: &Node<'_>) -> Option<(String, String)> {
    let node = unwrap_parens(node.clone());
    match node.kind().as_ref() {
        "identifier" => {
            let text = node.text().into_owned();
            Some((text.clone(), text))
        }
        "attribute" => {
            let mut cur = node.clone();
            while cur.kind() == "attribute" {
                cur = cur.field("object")?;
            }
            if cur.kind() == "identifier" {
                Some((one_line(&node), cur.text().into_owned()))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Whether two Python literal values can never compare equal (`True == 1` is respected).
fn guard_values_disjoint(a: &GuardValue, b: &GuardValue) -> bool {
    match (a, b) {
        (GuardValue::Str(x), GuardValue::Str(y)) => x != y,
        (GuardValue::Int(x), GuardValue::Int(y)) => x != y,
        (GuardValue::Bool(x), GuardValue::Bool(y)) => x != y,
        (GuardValue::None, GuardValue::None) => false,
        (GuardValue::None, _)
        | (_, GuardValue::None)
        | (GuardValue::Str(_), GuardValue::Int(_) | GuardValue::Bool(_))
        | (GuardValue::Int(_) | GuardValue::Bool(_), GuardValue::Str(_)) => true,
        (GuardValue::Int(x), GuardValue::Bool(b)) | (GuardValue::Bool(b), GuardValue::Int(x)) => {
            *x != i128::from(*b)
        }
    }
}

/// Whether two guard predicates on the same unmodified variable cannot both hold.
fn guard_preds_contradict(a: &GuardPred, b: &GuardPred) -> bool {
    match (a, b) {
        (GuardPred::Eq(x), GuardPred::Eq(y)) => guard_values_disjoint(x, y),
        (GuardPred::Eq(x), GuardPred::Ne(y)) | (GuardPred::Ne(y), GuardPred::Eq(x)) => x == y,
        (GuardPred::Eq(x), GuardPred::In(ys)) | (GuardPred::In(ys), GuardPred::Eq(x)) => {
            ys.iter().all(|y| guard_values_disjoint(x, y))
        }
        (GuardPred::In(xs), GuardPred::In(ys)) => xs
            .iter()
            .all(|x| ys.iter().all(|y| guard_values_disjoint(x, y))),
        _ => false,
    }
}

/// Collects conjunctive equality/membership guard facts from an `if`/`elif` condition.
fn extract_condition_guards(cond: &Node<'_>, guard_line: usize, out: &mut Vec<GuardFact>) {
    let cond = unwrap_parens(cond.clone());
    if cond.kind() == "boolean_operator" {
        if cond
            .field("operator")
            .is_some_and(|op| op.text().as_ref() == "and")
        {
            if let Some(left) = cond.field("left") {
                extract_condition_guards(&left, guard_line, out);
            }
            if let Some(right) = cond.field("right") {
                extract_condition_guards(&right, guard_line, out);
            }
        }
        return;
    }
    if cond.kind() != "comparison_operator" {
        return;
    }
    let named: Vec<_> = cond.children().filter(Node::is_named).collect();
    if named.len() != 2 {
        return;
    }
    let lhs = &named[0];
    let rhs = &named[1];
    let op_tokens: Vec<_> = cond
        .children()
        .filter(|child| {
            !child.is_named()
                && child.range().start >= lhs.range().end
                && child.range().end <= rhs.range().start
        })
        .map(|child| child.text().into_owned())
        .collect();
    let op = op_tokens.join(" ");
    match op.as_str() {
        "==" | "is" => {
            if let (Some((var, root)), Some(val)) = (guard_var(lhs), parse_guard_literal(rhs)) {
                out.push(GuardFact {
                    var,
                    root,
                    guard_line,
                    pred: GuardPred::Eq(val),
                });
            } else if let (Some(val), Some((var, root))) =
                (parse_guard_literal(lhs), guard_var(rhs))
            {
                out.push(GuardFact {
                    var,
                    root,
                    guard_line,
                    pred: GuardPred::Eq(val),
                });
            }
        }
        "!=" | "is not" => {
            if let (Some((var, root)), Some(val)) = (guard_var(lhs), parse_guard_literal(rhs)) {
                out.push(GuardFact {
                    var,
                    root,
                    guard_line,
                    pred: GuardPred::Ne(val),
                });
            } else if let (Some(val), Some((var, root))) =
                (parse_guard_literal(lhs), guard_var(rhs))
            {
                out.push(GuardFact {
                    var,
                    root,
                    guard_line,
                    pred: GuardPred::Ne(val),
                });
            }
        }
        "in" => {
            if let (Some((var, root)), Some(vals)) = (guard_var(lhs), parse_guard_literals(rhs)) {
                out.push(GuardFact {
                    var,
                    root,
                    guard_line,
                    pred: GuardPred::In(vals),
                });
            }
        }
        _ => {}
    }
}

/// Active `if`/`elif` guard facts enclosing `node` below `function`.
fn guards_of(node: &Node<'_>, function: &Node<'_>) -> Vec<GuardFact> {
    let mut facts = Vec::new();
    let mut below = node.clone();
    for above in node.ancestors() {
        if above.range() == function.range() {
            break;
        }
        if matches!(above.kind().as_ref(), "if_statement" | "elif_clause")
            && above
                .field("consequence")
                .is_some_and(|body| body.range() == below.range())
            && let Some(cond) = above.field("condition")
        {
            extract_condition_guards(&cond, line(&above), &mut facts);
        }
        below = above;
    }
    facts
}

/// Whether `inner` lies completely inside the byte range of `around`.
fn within(inner: &Node<'_>, around: &Node<'_>) -> bool {
    let (inner, around) = (inner.range(), around.range());
    around.start <= inner.start && inner.end <= around.end
}

/// One function, with the nodes of its own scope.
struct Function<'t> {
    node: Node<'t>,
    name: String,
    nodes: Vec<Node<'t>>,
    /// Each name the function changes, with the line of the change.
    writes: Vec<(String, usize)>,
    /// Nested functions defined in this scope that mutate outer state or yield.
    impure_locals: HashSet<String>,
    /// Local variables bound to stateful random generators.
    rng_vars: HashSet<String>,
}

impl<'t> Function<'t> {
    fn new(node: Node<'t>) -> Option<Self> {
        let name = node.field("name")?.text().into_owned();
        let body = node.field("body")?;
        let mut nodes = Vec::new();
        scope(&body, &mut nodes);
        let writes = (nodes.iter())
            .flat_map(|inner| (writes(inner).into_iter()).map(|name| (name, line(inner))))
            .collect();
        let impure_locals = impure_nested_defs(&body);
        let mut rng_vars = HashSet::new();
        for inner in &nodes {
            if inner.kind() == "assignment"
                && let Some(left) = inner.field("left").filter(|l| l.kind() == "identifier")
                && let Some(right) = inner.field("right")
                && is_rng_expr(&right, &rng_vars)
            {
                rng_vars.insert(left.text().into_owned());
            }
        }
        Some(Self {
            node,
            name,
            nodes,
            writes,
            impure_locals,
            rng_vars,
        })
    }

    fn is_impure_local_or_rng(&self, call: &Node<'_>) -> bool {
        let Some(function) = call.field("function") else {
            return false;
        };
        match function.kind().as_ref() {
            "identifier" => self.impure_locals.contains(function.text().as_ref()),
            "attribute" => root_name(&function).is_some_and(|root| self.rng_vars.contains(&root)),
            _ => false,
        }
    }

    fn calls(&self) -> impl Iterator<Item = &Node<'t>> {
        (self.nodes.iter()).filter(|node| {
            node.kind() == "call" && pure(node) && !self.is_impure_local_or_rng(node)
        })
    }

    /// Whether two guard sets contradict on a variable that is not written between them.
    fn guards_contradict(&self, a: &[GuardFact], b: &[GuardFact], later_line: usize) -> bool {
        for ga in a {
            for gb in b {
                if ga.var != gb.var || !guard_preds_contradict(&ga.pred, &gb.pred) {
                    continue;
                }
                let lo = ga.guard_line.min(gb.guard_line);
                let modified = self
                    .writes
                    .iter()
                    .any(|(name, at)| *name == ga.root && lo <= *at && *at <= later_line);
                if !modified {
                    return true;
                }
            }
        }
        false
    }

    /// Whether a node of `kinds` around `node` in this function has one of the texts `found`.
    fn inside_any(&self, node: &Node<'_>, kinds: &[&str], found: &HashSet<String>) -> bool {
        (node.ancestors())
            .take_while(|above| above.range() != self.node.range())
            .any(|above| {
                kinds.contains(&above.kind().as_ref()) && found.contains(&one_line(&above))
            })
    }

    /// Lines of the first run of occurrences of one expression with nothing it reads written in
    /// between and not split across mutually exclusive branch arms.
    fn repeated_lines(&self, nodes: Vec<&Node<'t>>) -> Option<Vec<usize>> {
        if nodes.len() < 2 {
            return None;
        }
        let read = reads(nodes[0]);
        let changed: Vec<usize> = (self.writes.iter())
            .filter(|(name, _)| read.contains(name))
            .map(|(_, line)| *line)
            .collect();
        let mut runs: Vec<Vec<&Node<'t>>> = vec![Vec::new()];
        for node in nodes {
            let split = runs
                .last()
                .and_then(|run| run.last())
                .is_some_and(|before| {
                    (changed.iter()).any(|at| line(before) <= *at && *at < line(node))
                });
            if split {
                runs.push(Vec::new());
            }
            runs.last_mut().expect("runs starts with one").push(node);
        }
        runs.into_iter().find_map(|run| {
            let paths: Vec<_> = run.iter().map(|node| arms(node, &self.node)).collect();
            let terms: Vec<_> = run
                .iter()
                .map(|node| terminating_arm_ranges(node, &self.node))
                .collect();
            let guards: Vec<_> = run.iter().map(|node| guards_of(node, &self.node)).collect();
            (0..run.len()).find_map(|first| {
                let lines: Vec<usize> = (first..run.len())
                    .filter(|other| {
                        *other == first
                            || (!exclusive(
                                &paths[first],
                                &terms[first],
                                &paths[*other],
                                run[*other].range(),
                            ) && !self.guards_contradict(
                                &guards[first],
                                &guards[*other],
                                line(run[*other]),
                            ))
                    })
                    .map(|other| line(run[other]))
                    .collect();
                (lines.len() > 1).then_some(lines)
            })
        })
    }

    /// Local names assigned an expression matching `matches`.
    fn assigned_matching(&self, matches: impl Fn(&Node<'_>) -> bool) -> HashSet<String> {
        let mut names = HashSet::new();
        for node in &self.nodes {
            if node.kind() == "assignment"
                && let Some(left) = node.field("left").filter(|l| l.kind() == "identifier")
                && let Some(right) = node.field("right")
                && matches(&right)
            {
                names.insert(left.text().into_owned());
            }
        }
        names
    }

    /// Builds a repeated-call or repeated-mask finding for `text` across `lines`.
    fn repeated_finding(&self, kind: Kind, action: &str, text: &str, lines: &[usize]) -> Local {
        Local {
            kind,
            lines: lines.to_vec(),
            key: format!("{}\n{text}", self.name),
            evidence: format!(
                "{} {action} `{}` {} times, on {}, and changes nothing it reads in between.",
                self.name,
                quoted(text),
                lines.len(),
                listed(lines)
            ),
            weight: lines.len() * text.len(),
        }
    }

    /// The calls that the function computes more than once with nothing changed in between.
    fn repeated(&self) -> (Vec<Local>, HashSet<String>) {
        let mut by_text: HashMap<String, Vec<&Node<'t>>> = HashMap::new();
        for call in self.calls() {
            by_text.entry(one_line(call)).or_default().push(call);
        }
        let mut found: Vec<(String, Vec<usize>)> = Vec::new();
        for (text, calls) in by_text {
            if let Some(lines) = self.repeated_lines(calls) {
                found.push((text, lines));
            }
        }
        let texts: HashSet<String> = found.iter().map(|(text, _)| text.clone()).collect();
        let outermost = |text: &str| {
            (self.calls())
                .filter(|call| one_line(call) == text)
                .any(|call| !self.inside_any(call, &["call"], &texts))
        };
        let locals = (found.iter())
            .filter(|(text, _)| outermost(text))
            .map(|(text, lines)| self.repeated_finding(Kind::RepeatedCall, "computes", text, lines))
            .collect();
        (locals, texts)
    }

    /// Boolean masks and masked subscripts computed more than once with nothing written in
    /// between. Plain integer indexing such as `arr[i]` is left out.
    fn repeated_masks(&self, covered_calls: &HashSet<String>) -> Vec<Local> {
        let mask_vars = self.assigned_matching(is_mask_expr);
        let mut candidates: Vec<&Node<'t>> = Vec::new();
        for node in &self.nodes {
            match node.kind().as_ref() {
                "subscript" if !is_lhs(node) => {
                    let Some(idx) = node.field("subscript") else {
                        continue;
                    };
                    let fancy = is_mask_expr(&idx)
                        || (idx.kind() == "identifier" && mask_vars.contains(idx.text().as_ref()))
                        || idx.kind() == "list";
                    if fancy {
                        candidates.push(node);
                    }
                }
                "comparison_operator" => {
                    let in_mask_use = node
                        .ancestors()
                        .find(|above| above.kind() != "parenthesized_expression")
                        .is_some_and(|parent| {
                            matches!(
                                parent.kind().as_ref(),
                                "subscript" | "argument_list" | "keyword_argument"
                            )
                        });
                    if in_mask_use {
                        candidates.push(node);
                    }
                }
                _ => {}
            }
        }
        let mut by_text: HashMap<String, Vec<&Node<'t>>> = HashMap::new();
        for node in &candidates {
            by_text.entry(one_line(node)).or_default().push(node);
        }
        let mut found: Vec<(String, Vec<usize>)> = Vec::new();
        for (text, nodes) in by_text {
            if let Some(lines) = self.repeated_lines(nodes) {
                found.push((text, lines));
            }
        }
        let mut covered: HashSet<String> = found.iter().map(|(text, _)| text.clone()).collect();
        covered.extend(covered_calls.iter().cloned());
        let kinds = ["call", "subscript", "comparison_operator"];
        let outermost = |text: &str| {
            (candidates.iter())
                .filter(|node| one_line(node) == text)
                .any(|node| !self.inside_any(node, &kinds, &covered))
        };
        (found.iter())
            .filter(|(text, _)| outermost(text))
            .map(|(text, lines)| {
                self.repeated_finding(
                    Kind::RepeatedMask,
                    "evaluates mask or masked slice",
                    text,
                    lines,
                )
            })
            .collect()
    }

    /// The `for` loop or comprehension of this function that repeats `node`. A call in a `raise`
    /// or a `return` ends the loop, so it runs once. A `while` loop waits for something outside
    /// it to change, so a node in it is left out.
    fn loop_around(&self, node: &Node<'t>) -> Option<Node<'t>> {
        let mut below = node.clone();
        for above in node.ancestors() {
            if above.range() == self.node.range() {
                return None;
            }
            if matches!(
                above.kind().as_ref(),
                "raise_statement" | "return_statement"
            ) {
                return None;
            }
            match above.kind().as_ref() {
                "for_statement" => {
                    let once =
                        (above.field("right")).is_some_and(|right| right.range() == below.range());
                    if !once {
                        return Some(above);
                    }
                }
                "list_comprehension"
                | "dictionary_comprehension"
                | "set_comprehension"
                | "generator_expression" => {
                    let first_iterable = (above.children())
                        .find(|child| child.kind() == "for_in_clause")
                        .and_then(|clause| clause.field("right"));
                    let in_first_iterable = first_iterable.is_some_and(|iter| within(node, &iter));
                    if !in_first_iterable {
                        return Some(above);
                    }
                }
                "while_statement" => return None,
                _ => {}
            }
            below = above;
        }
        None
    }

    /// The calls that a loop or comprehension repeats though it changes nothing they read. A call
    /// with no argument counts only at the end of a chain of calls, as `.mean()` after a
    /// `groupby`, because such a call on a plain name often reads state that the loop changes.
    fn invariant(&self) -> Vec<Local> {
        let mut found: Vec<(Node<'t>, usize)> = Vec::new();
        for call in self.calls() {
            let used = call
                .parent()
                .is_none_or(|parent| parent.kind() != "expression_statement");
            let chained = (call.field("function"))
                .filter(|function| function.kind() == "attribute")
                .and_then(|function| function.field("object"))
                .is_some_and(|object| {
                    object
                        .dfs()
                        .any(|inner| matches!(inner.kind().as_ref(), "call" | "subscript"))
                });
            let arguments = chained
                || (call.field("arguments")).is_some_and(|arguments| {
                    arguments.children().any(|argument| argument.is_named())
                });
            if !used || !arguments {
                continue;
            }
            let Some(repeating) = self.loop_around(call) else {
                continue;
            };
            let mut inside = vec![repeating.clone()];
            scope(&repeating, &mut inside);
            let changed: HashSet<String> = inside.iter().flat_map(writes).collect();
            if reads(call).is_disjoint(&changed) {
                found.push((call.clone(), line(&repeating)));
            }
        }
        let texts: HashSet<String> = found.iter().map(|(call, _)| one_line(call)).collect();
        let mut seen = HashSet::new();
        (found.iter())
            .filter(|(call, _)| !self.inside_any(call, &["call"], &texts))
            .filter(|(call, _)| seen.insert(one_line(call)))
            .map(|(call, repeating)| {
                let text = one_line(call);
                Local {
                    kind: Kind::LoopInvariantCall,
                    lines: vec![line(call)],
                    key: format!("{}\n{text}", self.name),
                    evidence: format!(
                        "The loop on line {repeating} of {} computes `{}` on every pass, and changes nothing that the call reads.",
                        self.name,
                        quoted(&text)
                    ),
                    weight: text.len(),
                }
            })
            .collect()
    }

    /// Full diffs, sorts, argsorts or cumulative sums built only to read one element or a small
    /// head/tail slice.
    fn materialized_for_one(&self) -> Vec<Local> {
        let mut found = Vec::new();
        for node in &self.nodes {
            if node.kind() == "subscript" && !is_lhs(node) {
                let Some(value) = node.field("value") else {
                    continue;
                };
                let Some(idx) = node.field("subscript") else {
                    continue;
                };
                let idx_text = one_line(&idx);
                let reason = if value.kind() == "call" {
                    match (called_method_name(&value).as_deref(), idx_text.as_str()) {
                        (Some("diff"), "0" | "-1") => Some(format!(
                            "builds the full diff array only to take element {idx_text}"
                        )),
                        (Some("sorted" | "sort"), "0" | "-1") => Some(format!(
                            "sorts the whole input only to take element {idx_text}, which min or max finds in one pass"
                        )),
                        (Some("argsort"), "0" | "-1") => Some(format!(
                            "computes a full argsort only to take element {idx_text}, which argmin or argmax finds in one pass"
                        )),
                        (Some("cumsum"), "-1") => Some(
                            "builds the full cumulative sum only to take its last element, which sum computes directly"
                                .to_owned(),
                        ),
                        _ => None,
                    }
                } else if value.kind() == "attribute"
                    && value
                        .field("attribute")
                        .is_some_and(|attr| attr.text().as_ref() == "iloc")
                    && value.field("object").is_some_and(|obj| {
                        obj.kind() == "call"
                            && called_method_name(&obj).as_deref() == Some("sort_values")
                    })
                    && matches!(idx_text.as_str(), "0" | "-1")
                {
                    Some(format!(
                        "sorts the whole frame only to take row {idx_text}, which idxmin, idxmax, nsmallest or nlargest avoids"
                    ))
                } else {
                    None
                };
                if let Some(reason) = reason {
                    found.push(self.materialized_finding(node, &reason));
                }
            } else if node.kind() == "call"
                && matches!(called_method_name(node).as_deref(), Some("head" | "tail"))
                && let Some(function) = node.field("function")
                && function.kind() == "attribute"
                && function.field("object").is_some_and(|obj| {
                    obj.kind() == "call"
                        && called_method_name(&obj).as_deref() == Some("sort_values")
                })
                && let Some(args) = node.field("arguments")
            {
                let count = args
                    .children()
                    .find(Node::is_named)
                    .and_then(|arg| arg.text().parse::<usize>().ok())
                    .unwrap_or(5);
                if count <= 20 {
                    found.push(self.materialized_finding(
                        node,
                        &format!(
                            "sorts the whole frame only to keep {count} rows, which nsmallest or nlargest avoids"
                        ),
                    ));
                }
            }
        }
        found
    }

    /// Builds a `MaterializedForOne` finding for `node` with `reason`.
    fn materialized_finding(&self, node: &Node<'_>, reason: &str) -> Local {
        let text = one_line(node);
        Local {
            kind: Kind::MaterializedForOne,
            lines: vec![line(node)],
            key: format!("{}\n{text}", self.name),
            evidence: format!("`{}` in {} {reason}.", quoted(&text), self.name),
            weight: text.len(),
        }
    }

    /// O(n*m) scans inside loops: membership tests against a list, or filtering a whole frame on
    /// every iteration instead of grouping once.
    fn linear_scans(&self) -> Vec<Local> {
        let list_vars = self.assigned_matching(is_list_expr);
        let mut found = Vec::new();
        let mut seen = HashSet::new();
        for node in &self.nodes {
            let Some(repeating) = self.loop_around(node) else {
                continue;
            };
            let mut inside = vec![repeating.clone()];
            scope(&repeating, &mut inside);
            let changed: HashSet<String> = inside.iter().flat_map(writes).collect();
            if node.kind() == "comparison_operator" {
                let has_in = node
                    .children()
                    .any(|child| matches!(child.text().as_ref(), "in" | "not in"));
                let rhs = node.children().filter(Node::is_named).last();
                if has_in && let Some(rhs) = rhs {
                    let linear_literal = rhs.kind() == "list"
                        && rhs.children().filter(Node::is_named).count() >= LINEAR_LIST_LEN;
                    let linear_var = rhs.kind() == "identifier"
                        && list_vars.contains(rhs.text().as_ref())
                        && !changed.contains(rhs.text().as_ref());
                    if linear_literal || linear_var {
                        let text = one_line(node);
                        if seen.insert((line(node), text.clone())) {
                            found.push(Local {
                                kind: Kind::LinearScanInLoop,
                                lines: vec![line(node)],
                                key: format!("{}\n{text}", self.name),
                                evidence: format!(
                                    "The loop on line {} of {} tests `{}` against a list on every pass; a set checks membership in constant time.",
                                    line(&repeating),
                                    self.name,
                                    quoted(&text)
                                ),
                                weight: text.len(),
                            });
                        }
                    }
                }
            } else if node.kind() == "subscript"
                && !is_lhs(node)
                && let Some(value) = node.field("value")
                && let Some(idx) = node.field("subscript")
                && idx.kind() == "comparison_operator"
            {
                let frame = if value.kind() == "attribute"
                    && value
                        .field("attribute")
                        .is_some_and(|attr| attr.text().as_ref() == "loc")
                {
                    value.field("object").unwrap_or(value)
                } else {
                    value
                };
                let Some(frame_name) = root_name(&frame) else {
                    continue;
                };
                if changed.contains(&frame_name) {
                    continue;
                }
                let filters_self = idx.dfs().any(|inner| {
                    inner.kind() == "subscript"
                        && inner
                            .field("value")
                            .and_then(|v| root_name(&v))
                            .is_some_and(|name| name == frame_name)
                });
                let depends_on_loop = !reads(&idx).is_disjoint(&changed);
                if filters_self && depends_on_loop {
                    let text = one_line(node);
                    if seen.insert((line(node), text.clone())) {
                        found.push(Local {
                            kind: Kind::LinearScanInLoop,
                            lines: vec![line(node)],
                            key: format!("{}\n{text}", self.name),
                            evidence: format!(
                                "The loop on line {} of {} filters `{frame_name}` with `{}` on every pass; grouping once avoids rescanning the frame.",
                                line(&repeating),
                                self.name,
                                quoted(&text)
                            ),
                            weight: text.len() * 2,
                        });
                    }
                }
            }
        }
        found
    }

    /// Every outermost expression of the function that sets every element of one array against
    /// every element of another, as `prices[:, None] - bids`.
    fn outers(&self) -> Vec<Node<'t>> {
        let adds_axis = |subscript: &Node<'_>| {
            subscript
                .field_children("subscript")
                .any(|index| index.kind() == "none" || index.text().ends_with("newaxis"))
        };
        let mut found: Vec<Node<'t>> = Vec::new();
        for node in self
            .nodes
            .iter()
            .filter(|node| node.kind() == "subscript" && adds_axis(node))
        {
            let mut whole = None;
            for above in node.ancestors() {
                match above.kind().as_ref() {
                    "binary_operator" | "comparison_operator" => whole = Some(above),
                    "parenthesized_expression" | "unary_operator" => {}
                    _ => break,
                }
            }
            if let Some(whole) = whole
                && !found
                    .iter()
                    .any(|existing| existing.range() == whole.range())
            {
                found.push(whole);
            }
        }
        found
    }

    /// Whether `node` reduces or contracts an array (a reduction call or `@` matrix multiply).
    fn reduction_kind(node: &Node<'_>) -> Option<bool> {
        match node.kind().as_ref() {
            "binary_operator"
                if node
                    .field("operator")
                    .is_some_and(|op| op.text().as_ref() == "@") =>
            {
                Some(true)
            }
            "call" => {
                let name = called_method_name(node)?;
                if CONTRACTORS.contains(&name.as_str()) {
                    return Some(true);
                }
                if REDUCERS.contains(&name.as_str()) {
                    let has_axis = (node.field("arguments")).is_some_and(|arguments| {
                        (arguments.children())
                            .filter(|argument| argument.kind() == "keyword_argument")
                            .any(|argument| {
                                (argument.field("name")).is_some_and(|n| n.text() == "axis")
                            })
                    });
                    return Some(has_axis);
                }
                None
            }
            _ => None,
        }
    }
}

/// A function that returns a matrix of every element against every other: its line and text.
type Outer = (usize, String);

/// Whether `text` calls the helper named `helper`, directly or as a method.
fn calls_helper(text: &str, helper: &str) -> bool {
    text.contains(&format!(".{helper}(")) || text.starts_with(&format!("{helper}("))
}

/// Whether `node` reads the tainted variable `name` as an array value (not as an attribute
/// container like `solved.fun`, where `solved` is a result object).
fn uses_array(node: &Node<'_>, name: &str) -> bool {
    for inner in node.dfs().filter(|inner| inner.kind() == "identifier") {
        if inner.text().as_ref() != name {
            continue;
        }
        let Some(parent) = inner.parent() else {
            return true;
        };
        if parent.kind() == "attribute"
            && parent
                .field("object")
                .is_some_and(|obj| obj.range() == inner.range())
        {
            let attr = parent
                .field("attribute")
                .map(|attr| attr.text().into_owned());
            if attr
                .as_deref()
                .is_some_and(|a| REDUCERS.contains(&a) || matches!(a, "T" | "real" | "imag"))
            {
                return true;
            }
            continue;
        }
        if parent.kind() == "keyword_argument"
            && parent
                .field("name")
                .is_some_and(|kw| kw.range() == inner.range())
        {
            continue;
        }
        return true;
    }
    false
}

/// Whether `rhs` transforms a tainted matrix into another matrix of the same shape (rather than
/// passing it as an initial guess to a solver or optimizer).
fn preserves_matrix(rhs: &Node<'_>, name: &str) -> bool {
    if !uses_array(rhs, name) {
        return false;
    }
    match rhs.kind().as_ref() {
        "binary_operator"
        | "unary_operator"
        | "comparison_operator"
        | "subscript"
        | "parenthesized_expression" => true,
        "call" => !called_method_name(rhs).is_some_and(|c| {
            matches!(
                c.as_str(),
                "least_squares"
                    | "minimize"
                    | "linprog"
                    | "solve_ivp"
                    | "root"
                    | "brentq"
                    | "fit"
                    | "fit_transform"
            )
        }),
        _ => false,
    }
}

/// Returns the tracked matrix metadata for the first variable preserved by `right`, in
/// deterministic name order.
fn preserved_matrix<T: Clone>(tracked: &BTreeMap<String, T>, right: &Node<'_>) -> Option<T> {
    tracked
        .iter()
        .find_map(|(name, info)| preserves_matrix(right, name).then(|| info.clone()))
}

/// Functions that return an outer-broadcast matrix, mapped to its build line and text.
fn returned_outers(functions: &[Function<'_>]) -> BTreeMap<String, Outer> {
    let mut returned: BTreeMap<String, Outer> = BTreeMap::new();
    for function in functions {
        let outers = function.outers();
        if outers.is_empty() {
            continue;
        }
        let mut bound: BTreeMap<String, Outer> = BTreeMap::new();
        for node in &function.nodes {
            if node.kind() == "assignment"
                && let Some(left) = node.field("left").filter(|l| l.kind() == "identifier")
                && let Some(right) = node.field("right")
            {
                if let Some(outer) = outers.iter().find(|o| within(o, &right)) {
                    bound.insert(left.text().into_owned(), (line(outer), one_line(outer)));
                } else if let Some(hit) = preserved_matrix(&bound, &right) {
                    bound.insert(left.text().into_owned(), hit);
                }
            }
            if node.kind() == "return_statement" {
                if let Some(outer) = outers.iter().find(|o| within(o, node)) {
                    returned.insert(function.name.clone(), (line(outer), one_line(outer)));
                    break;
                }
                if let Some(hit) = bound
                    .iter()
                    .find_map(|(name, info)| uses_array(node, name).then(|| info.clone()))
                {
                    returned.insert(function.name.clone(), hit);
                    break;
                }
            }
        }
    }
    returned
}

/// The matrices that the functions build and reduce or contract, in one function or in a caller
/// of the function that returns the matrix, tracking local variable bindings in between.
fn reduced(functions: &[Function<'_>]) -> Vec<Local> {
    let returned = returned_outers(functions);
    let mut found = Vec::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    for function in functions {
        let outers = function.outers();
        let mut tainted: BTreeMap<String, (usize, String, String)> = BTreeMap::new();
        for node in &function.nodes {
            if node.kind() == "assignment"
                && let Some(left) = node.field("left").filter(|l| l.kind() == "identifier")
                && let Some(right) = node.field("right")
            {
                let right_text = right.text();
                if let Some(outer) = outers.iter().find(|o| within(o, &right)) {
                    tainted.insert(
                        left.text().into_owned(),
                        (line(outer), one_line(outer), String::new()),
                    );
                } else if let Some((helper, (built, text))) = returned
                    .iter()
                    .find(|(helper, _)| calls_helper(&right_text, helper))
                {
                    tainted.insert(
                        left.text().into_owned(),
                        (*built, text.clone(), format!(", through {helper}")),
                    );
                } else if let Some(hit) = preserved_matrix(&tainted, &right) {
                    tainted.insert(left.text().into_owned(), hit);
                }
            }
            let Some(explicit_sink) = Function::reduction_kind(node) else {
                continue;
            };
            let node_text = node.text();
            let source = if let Some(outer) = outers.iter().find(|o| within(o, node)) {
                Some((line(outer), one_line(outer), String::new()))
            } else if let Some((helper, (built, text))) = returned
                .iter()
                .find(|(helper, _)| calls_helper(&node_text, helper))
            {
                Some((*built, text.clone(), format!(", through {helper}")))
            } else if let Some(hit) = tainted
                .iter()
                .find_map(|(name, info)| uses_array(node, name).then(|| info.clone()))
            {
                Some(hit)
            } else if explicit_sink && node.kind() == "call" {
                outers
                    .iter()
                    .find(|outer| line(node) > outer.end_pos().line() + 1 && !within(node, outer))
                    .map(|outer| (line(outer), one_line(outer), String::new()))
            } else {
                None
            };
            if let Some((built, text, by)) = source
                && seen.insert((function.name.clone(), text.clone()))
            {
                let at = line(node);
                found.push(Local {
                    kind: Kind::MatrixReduced,
                    lines: vec![built, at],
                    key: format!("{}\n{text}", function.name),
                    evidence: format!(
                        "`{}` holds one value for each pair of elements of its two sides, and line {at} of {} reduces it{by}.",
                        quoted(&text),
                        function.name
                    ),
                    weight: text.len(),
                });
            }
        }
    }
    found
}

/// The facts of the Python file at `path`, whose parsed source is `root`. A test repeats a call
/// to say what it checks, so the calls of a test file are left out.
/// A finding for each join validation or uniqueness test that repeats a proven guarantee.
fn redundant_key_checks(root: &Root) -> Vec<Local> {
    crate::key_guarantees::KeyGuarantees::new()
        .redundant_checks(root)
        .into_iter()
        .map(|check| Local {
            kind: Kind::RedundantKeyCheck,
            lines: vec![check.line],
            key: check.subject,
            evidence: check.evidence,
            weight: 2,
        })
        .collect()
}

pub(super) fn facts(path: &Path, root: &Root) -> Facts {
    let mut facts = Facts::default();
    let mut functions = Vec::new();
    for node in root.root().dfs() {
        if node.kind() == "function_definition" {
            if let Some(name) = node.field("name") {
                facts.functions.push((
                    name.text().into_owned(),
                    line(&node),
                    node.end_pos().line() + 1,
                ));
            }
            functions.extend(Function::new(node));
        }
    }
    let test = source::is_test(path);
    for function in &functions {
        if !test {
            let (repeated, covered_calls) = function.repeated();
            facts.local.extend(repeated);
            facts.local.extend(function.repeated_masks(&covered_calls));
            facts.local.extend(function.invariant());
            facts.local.extend(function.materialized_for_one());
            facts.local.extend(function.linear_scans());
        }
    }
    facts.local.extend(reduced(&functions));
    if !test {
        facts.local.extend(redundant_key_checks(root));
    }
    facts
}
