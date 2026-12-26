//! The work that Python code does again or for nothing, read from the syntax of one file at a
//! time, including repeated calls, masks, loop-invariant work, and linear scans.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;

use xpd_facts::calls::{CallEffect, CallEffects};
use xpd_models::sets::builtins::{FRESH_ALLOCATORS, IMPURE, PURE_METHODS};
use xpd_python::query::{called_method_name, imports_of, is_label, root_name};
use xpd_python::{PyNode, SynField, SynKind};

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

/// Single-pass iterators and generators whose results exhaust after one traversal.
const ITERATORS: &[&str] = &[
    "accumulate",
    "aiter",
    "batched",
    "chain",
    "combinations",
    "combinations_with_replacement",
    "compress",
    "cycle",
    "dropwhile",
    "filterfalse",
    "glob",
    "iglob",
    "islice",
    "iterdir",
    "iteritems",
    "iterrows",
    "itertuples",
    "pairwise",
    "permutations",
    "product",
    "rglob",
    "scandir",
    "starmap",
    "takewhile",
    "tee",
    "walk",
    "zip_longest",
];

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

type Occurrence = (usize, Range<usize>);
type RepeatedGroup = (String, Vec<Occurrence>);

/// Work that one function does again or for nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub rule: &'static str,
    /// The lines of its places, the first of them first.
    pub lines: Vec<usize>,
    /// The byte ranges of the matched expressions in source order.
    pub spans: Vec<Range<usize>>,
    pub message: String,
}

impl Finding {
    fn at(rule: &'static str, node: PyNode<'_>, message: String) -> Self {
        Self {
            rule,
            lines: vec![node.line()],
            spans: vec![node.range()],
            message,
        }
    }
}

/// The text of `node` on one line.
fn one_line(node: PyNode<'_>) -> String {
    node.text().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `text` cut to the length the evidence quotes.
fn quoted(text: &str) -> String {
    if text.chars().count() <= QUOTED_CHARS {
        return text.to_owned();
    }
    let cut: String = text.chars().take(QUOTED_CHARS).collect();
    format!("{cut}…")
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
/// classes and lambdas inside it. Nested `def`/`class` nodes themselves are included because
/// executing them binds their names in the enclosing scope.
fn scope<'t>(node: PyNode<'t>, nodes: &mut Vec<PyNode<'t>>) {
    for child in node.children() {
        match child.kind() {
            SynKind::FunctionDefinition
            | SynKind::ClassDefinition
            | SynKind::DecoratedDefinition => {
                nodes.push(child);
            }
            SynKind::Lambda => {}
            _ => {
                nodes.push(child);
                scope(child, nodes);
            }
        }
    }
}

/// The names that `target`, the left side of an assignment or a loop, binds or changes.
fn targets<'t>(target: PyNode<'t>, names: &mut Vec<&'t str>) {
    match target.kind() {
        SynKind::Identifier | SynKind::Attribute | SynKind::Subscript => {
            names.extend(root_name(target));
        }
        _ => {
            for child in target.children() {
                targets(child, names);
            }
        }
    }
}

/// The names that `node` changes when it runs, apart from the ones it only reads.
fn writes(node: PyNode<'_>) -> Vec<&str> {
    let mut names = Vec::new();
    match node.kind() {
        SynKind::Assignment
        | SynKind::AugmentedAssignment
        | SynKind::ForStatement
        | SynKind::ForInClause => {
            if let Some(left) = node.field(SynField::Left) {
                targets(left, &mut names);
            }
        }
        SynKind::NamedExpression => {
            names.extend(node.field(SynField::Name).and_then(|name| root_name(name)));
        }
        SynKind::AsPattern => {
            if let Some(alias) = node.field(SynField::Alias) {
                targets(alias, &mut names);
            }
        }
        SynKind::DeleteStatement | SynKind::GlobalStatement | SynKind::NonlocalStatement => {
            for child in node.children() {
                targets(child, &mut names);
            }
        }
        SynKind::FunctionDefinition | SynKind::ClassDefinition => {
            names.extend(node.field(SynField::Name).map(xpd_python::PyNode::text));
        }
        SynKind::DecoratedDefinition => {
            if let Some(def) = node.field(SynField::Definition) {
                names.extend(def.field(SynField::Name).map(xpd_python::PyNode::text));
            }
        }
        SynKind::ImportStatement | SynKind::ImportFromStatement => {
            for (bound, _) in imports_of(node) {
                names.push(bound);
            }
        }
        SynKind::ExpressionStatement => {
            let called = node.child(0).filter(|call| call.kind() == SynKind::Call);
            let object = called
                .and_then(|call| call.field(SynField::Function))
                .filter(|function| function.kind() == SynKind::Attribute);
            names.extend(object.and_then(|function| root_name(function)));
        }
        SynKind::Call => {
            let changes = called_method_name(node).is_some_and(|name| IMPURE.contains(&name));
            let object = (node.field(SynField::Function))
                .filter(|function| function.kind() == SynKind::Attribute);
            if changes {
                names.extend(object.and_then(|function| root_name(function)));
            }
        }
        _ => {}
    }
    names
}

/// The names that `node` reads.
fn reads(node: PyNode<'_>) -> HashSet<&str> {
    node.dfs()
        .filter(|inner| inner.kind() == SynKind::Identifier && !is_label(*inner))
        .map(PyNode::text)
        .collect()
}

/// Whether `call` is worth computing once: it is no cheap built-in, it builds no object for its
/// caller, as a class does, and it is no single-pass iterator. What it does besides return its
/// value is for [`CallEffects::call`] to say.
fn pure(call: PyNode<'_>) -> bool {
    let Some(name) = called_method_name(call) else {
        return false;
    };
    !CHEAP.contains(&name)
        && !FRESH_ALLOCATORS.contains(&name)
        && !ITERATORS.contains(&name)
        && !name.starts_with("__")
        && !name.starts_with(char::is_uppercase)
        && call
            .parent()
            .is_none_or(|parent| parent.kind() != SynKind::Await)
        && !call
            .ancestors()
            .any(|above| above.kind() == SynKind::RaiseStatement)
}

/// Whether a block node unconditionally terminates control flow on its last statement.
fn block_terminates(block: PyNode<'_>) -> bool {
    let Some(last) = block.children().filter(|child| child.is_named()).last() else {
        return false;
    };
    matches!(
        last.kind(),
        SynKind::ReturnStatement
            | SynKind::RaiseStatement
            | SynKind::BreakStatement
            | SynKind::ContinueStatement
    )
}

/// Byte ranges of enclosing branch arms around `node` (below `function`) that unconditionally
/// terminate, so no statement outside those ranges can execute after `node`.
fn terminating_arm_ranges<'t>(node: PyNode<'t>, function: PyNode<'t>) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut below = node;
    for above in node.ancestors() {
        if above.range() == function.range() {
            break;
        }
        let is_branch_body = match above.kind() {
            SynKind::IfStatement => above
                .field(SynField::Consequence)
                .is_some_and(|body| body.range() == below.range()),
            SynKind::ElifClause
            | SynKind::ElseClause
            | SynKind::CaseClause
            | SynKind::ExceptClause => {
                above
                    .field(SynField::Consequence)
                    .or_else(|| above.field(SynField::Body))
                    .is_some_and(|body| body.range() == below.range())
                    || below.kind() == SynKind::Block
            }
            _ => false,
        };
        if is_branch_body && block_terminates(below) {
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
fn arms<'t>(node: PyNode<'t>, function: PyNode<'t>) -> Vec<(usize, usize)> {
    let mut arms = Vec::new();
    let mut below = node;
    for above in node.ancestors() {
        if above.range() == function.range() {
            break;
        }
        let inside = |field: SynField| {
            (above.field(field)).is_some_and(|held| held.range() == below.range())
        };
        let arm = match above.kind() {
            SynKind::IfStatement if inside(SynField::Consequence) => Some((above.range().start, 0)),
            SynKind::TryStatement if inside(SynField::Body) => {
                Some((above.range().start, TRY_BODY))
            }
            SynKind::ElifClause
            | SynKind::ElseClause
            | SynKind::CaseClause
            | SynKind::ExceptClause
                if !inside(SynField::Condition) =>
            {
                let statement = above
                    .parent()
                    .map_or(0, |statement| statement.range().start);
                Some((statement, above.range().start))
            }
            SynKind::ConditionalExpression => {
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
    a_term: &[Range<usize>],
    b_arms: &[(usize, usize)],
    b_range: Range<usize>,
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
fn is_lhs(node: PyNode<'_>) -> bool {
    let mut child = node;
    for above in node.ancestors() {
        match above.kind() {
            SynKind::Assignment
            | SynKind::AugmentedAssignment
            | SynKind::ForStatement
            | SynKind::ForInClause => {
                if above
                    .field(SynField::Left)
                    .is_some_and(|left| left.range() == child.range())
                {
                    return true;
                }
                return false;
            }
            SynKind::DeleteStatement => return true,
            SynKind::PatternList
            | SynKind::TuplePattern
            | SynKind::ListPattern
            | SynKind::ParenthesizedExpression => {
                child = above;
            }
            _ => return false,
        }
    }
    false
}

/// Whether `node` builds a boolean mask over an array, series or frame.
fn is_mask_expr(node: PyNode<'_>) -> bool {
    match node.kind() {
        SynKind::ComparisonOperator | SynKind::BooleanOperator | SynKind::NotOperator => true,
        SynKind::BinaryOperator => node
            .field(SynField::Operator)
            .is_some_and(|op| matches!(op.text(), "&" | "|" | "^")),
        SynKind::UnaryOperator => node
            .field(SynField::Operator)
            .is_some_and(|op| op.text() == "~"),
        SynKind::ParenthesizedExpression => node
            .children()
            .find(|child| child.is_named())
            .is_some_and(|inner| is_mask_expr(inner)),
        SynKind::Call => called_method_name(node).is_some_and(|name| MASK_CALLS.contains(&name)),
        _ => false,
    }
}

/// Whether `node` allocates a Python list value.
fn is_list_expr(node: PyNode<'_>) -> bool {
    match node.kind() {
        SynKind::List | SynKind::ListComprehension => true,
        SynKind::Call => {
            called_method_name(node).is_some_and(|name| matches!(name, "list" | "tolist"))
        }
        _ => false,
    }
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
struct GuardFact<'t> {
    var: String,
    root: &'t str,
    guard_line: usize,
    pred: GuardPred,
}

/// Unwraps parentheses around `node`.
fn unwrap_parens(node: PyNode<'_>) -> PyNode<'_> {
    let mut cur = node;
    while cur.kind() == SynKind::ParenthesizedExpression {
        let Some(inner) = cur.children().find(|child| child.is_named()) else {
            break;
        };
        cur = inner;
    }
    cur
}

/// Parses a plain Python literal node into a `GuardValue`.
fn parse_guard_literal(node: PyNode<'_>) -> Option<GuardValue> {
    let node = unwrap_parens(node);
    match node.kind() {
        SynKind::NoneLiteral => Some(GuardValue::None),
        SynKind::True => Some(GuardValue::Bool(true)),
        SynKind::False => Some(GuardValue::Bool(false)),
        SynKind::Integer => {
            let cleaned: String = node.text().chars().filter(|c| *c != '_').collect();
            cleaned.parse::<i128>().ok().map(GuardValue::Int)
        }
        SynKind::UnaryOperator => {
            let op = node.field(SynField::Operator)?.text();
            let arg = node.field(SynField::Argument)?;
            if op == "-" && arg.kind() == SynKind::Integer {
                let cleaned: String = arg.text().chars().filter(|c| *c != '_').collect();
                cleaned.parse::<i128>().ok().map(|v| GuardValue::Int(-v))
            } else {
                None
            }
        }
        SynKind::String => {
            if node
                .dfs()
                .any(|inner| inner.kind() == SynKind::Interpolation)
            {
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
fn parse_guard_literals(node: PyNode<'_>) -> Option<Vec<GuardValue>> {
    let node = unwrap_parens(node);
    if !matches!(node.kind(), SynKind::Set | SynKind::Tuple | SynKind::List) {
        return None;
    }
    let mut values = Vec::new();
    for child in node.children().filter(|child| child.is_named()) {
        values.push(parse_guard_literal(child)?);
    }
    (!values.is_empty()).then_some(values)
}

/// Extracts `(full_name, root_identifier)` when `node` is a plain identifier or dotted attribute.
fn guard_var(node: PyNode<'_>) -> Option<(String, &str)> {
    let node = unwrap_parens(node);
    match node.kind() {
        SynKind::Identifier => {
            let text = node.text();
            Some((text.to_owned(), text))
        }
        SynKind::Attribute => {
            let mut cur = node;
            while cur.kind() == SynKind::Attribute {
                cur = cur.field(SynField::Object)?;
            }
            if cur.kind() == SynKind::Identifier {
                Some((one_line(node), cur.text()))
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
fn extract_condition_guards<'t>(cond: PyNode<'t>, guard_line: usize, out: &mut Vec<GuardFact<'t>>) {
    let cond = unwrap_parens(cond);
    if cond.kind() == SynKind::BooleanOperator {
        if cond
            .field(SynField::Operator)
            .is_some_and(|op| op.text() == "and")
        {
            if let Some(left) = cond.field(SynField::Left) {
                extract_condition_guards(left, guard_line, out);
            }
            if let Some(right) = cond.field(SynField::Right) {
                extract_condition_guards(right, guard_line, out);
            }
        }
        return;
    }
    if cond.kind() != SynKind::ComparisonOperator {
        return;
    }
    let named: Vec<_> = cond.children().filter(|child| child.is_named()).collect();
    if named.len() != 2 {
        return;
    }
    let (lhs, rhs) = (named[0], named[1]);
    let op_tokens: Vec<_> = cond
        .children()
        .filter(|child| {
            !child.is_named()
                && child.range().start >= lhs.range().end
                && child.range().end <= rhs.range().start
        })
        .map(xpd_python::PyNode::text)
        .collect();
    let either_way = || {
        [(lhs, rhs), (rhs, lhs)]
            .into_iter()
            .find_map(|(name, value)| Some((guard_var(name)?, parse_guard_literal(value)?)))
    };
    let found = match op_tokens.join(" ").as_str() {
        "==" | "is" => either_way().map(|(name, value)| (name, GuardPred::Eq(value))),
        "!=" | "is not" => either_way().map(|(name, value)| (name, GuardPred::Ne(value))),
        "in" => guard_var(lhs)
            .zip(parse_guard_literals(rhs))
            .map(|(name, values)| (name, GuardPred::In(values))),
        _ => None,
    };
    out.extend(found.map(|((var, root), pred)| GuardFact {
        var,
        root,
        guard_line,
        pred,
    }));
}

/// Active `if`/`elif` guard facts enclosing `node` below `function`.
fn guards_of<'t>(node: PyNode<'t>, function: PyNode<'t>) -> Vec<GuardFact<'t>> {
    let mut facts = Vec::new();
    let mut below = node;
    for above in node.ancestors() {
        if above.range() == function.range() {
            break;
        }
        if matches!(above.kind(), SynKind::IfStatement | SynKind::ElifClause)
            && above
                .field(SynField::Consequence)
                .is_some_and(|body| body.range() == below.range())
            && let Some(cond) = above.field(SynField::Condition)
        {
            extract_condition_guards(cond, above.line(), &mut facts);
        }
        below = above;
    }
    facts
}

/// Records `(lhs, rhs)` alias pairs from a binding of `left` to `right`, recursing into aligned
/// tuple/list unpacking patterns such as `a, b = x, y` or `for a, b in ((x, 1), (y, 2)):`.
fn record_binding_aliases<'t>(
    left: PyNode<'t>,
    right: PyNode<'t>,
    aliases: &mut Vec<(&'t str, &'t str)>,
) {
    match (left.kind(), right.kind()) {
        (SynKind::Identifier, SynKind::Identifier) => {
            aliases.push((left.text(), right.text()));
        }
        (
            SynKind::PatternList | SynKind::TuplePattern | SynKind::ListPattern,
            SynKind::ExpressionList | SynKind::Tuple | SynKind::List,
        ) => {
            for (l_item, r_item) in left.named_children().zip(right.named_children()) {
                record_binding_aliases(l_item, r_item, aliases);
            }
        }
        _ => {}
    }
}

/// Collects alias pairs `(a, b)` where `a = b`, `a, b = x, y`, or `for a in (b, ...):` binds
/// local names to existing referents so mutations through one name are visible to reads of the
/// other.
/// Local names mutated in place through subscript/attribute writes, augmented assignments,
/// deletions, or mutating calls.
fn collect_mutated_bindings<'t>(
    nodes: &[PyNode<'t>],
    effects: &CallEffects<'t>,
) -> HashSet<&'t str> {
    let mut mutated = HashSet::new();
    for node in nodes {
        match node.kind() {
            SynKind::Assignment => {
                if let Some(left) = node.field(SynField::Left)
                    && matches!(left.kind(), SynKind::Subscript | SynKind::Attribute)
                {
                    mutated.extend(root_name(left));
                }
            }
            SynKind::AugmentedAssignment => {
                if let Some(left) = node.field(SynField::Left) {
                    mutated.extend(root_name(left));
                }
            }
            SynKind::DeleteStatement => {
                for child in node.children() {
                    if matches!(child.kind(), SynKind::Subscript | SynKind::Attribute) {
                        mutated.extend(root_name(child));
                    }
                }
            }
            SynKind::ExpressionStatement => {
                if let Some(call) = node.child(0).filter(|c| c.kind() == SynKind::Call)
                    && let Some(function) = call
                        .field(SynField::Function)
                        .filter(|f| f.kind() == SynKind::Attribute)
                    && !called_method_name(call).is_some_and(|name| PURE_METHODS.contains(&name))
                {
                    mutated.extend(root_name(function));
                }
            }
            SynKind::Call => {
                mutated.extend(effects.mutated_arg_names(*node));
                if called_method_name(*node).is_some_and(|name| IMPURE.contains(&name))
                    && let Some(function) = node
                        .field(SynField::Function)
                        .filter(|f| f.kind() == SynKind::Attribute)
                {
                    mutated.extend(root_name(function));
                }
            }
            _ => {}
        }
    }
    mutated
}

fn collect_aliases<'t>(nodes: &[PyNode<'t>]) -> Vec<(&'t str, &'t str)> {
    let mut aliases = Vec::new();
    for node in nodes {
        match node.kind() {
            SynKind::Assignment => {
                if let Some(left) = node.field(SynField::Left)
                    && let Some(right) = node.field(SynField::Right)
                {
                    record_binding_aliases(left, right, &mut aliases);
                }
            }
            SynKind::ForStatement | SynKind::ForInClause => {
                if let Some(left) = node.field(SynField::Left)
                    && let Some(right) = node
                        .field(SynField::Right)
                        .filter(|r| matches!(r.kind(), SynKind::Tuple | SynKind::List))
                {
                    for item in right.named_children() {
                        record_binding_aliases(left, item, &mut aliases);
                    }
                }
            }
            _ => {}
        }
    }
    aliases
}

/// Closes `changed` symmetrically under `aliases` so mutating any alias marks its target written.
fn expand_aliases<'t>(changed: &mut HashSet<&'t str>, aliases: &[(&'t str, &'t str)]) {
    loop {
        let mut grew = false;
        for (a, b) in aliases {
            let has_a = changed.contains(a);
            let has_b = changed.contains(b);
            if has_a && !has_b {
                changed.insert(*b);
                grew = true;
            } else if has_b && !has_a {
                changed.insert(*a);
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
}

/// Whether `inner` lies completely inside the byte range of `around`.
fn within<'t>(inner: PyNode<'t>, around: PyNode<'t>) -> bool {
    let (inner, around) = (inner.range(), around.range());
    around.start <= inner.start && inner.end <= around.end
}

/// Whether the value returned by `call` is mutated inside `repeating`, either directly through a
/// chained non-pure method call (such as `clone(base).fit(...)`) or through a local variable it is
/// assigned to (such as `est = make_estimator(cfg); est.fit(...)` or `buf[0] = val`).
fn result_mutated_in_loop<'t>(call: PyNode<'t>, repeating: PyNode<'t>) -> bool {
    let mut expr = call;
    while let Some(parent) = expr.parent() {
        if parent.kind() == SynKind::ParenthesizedExpression {
            expr = parent;
        } else {
            break;
        }
    }
    let Some(parent) = expr.parent() else {
        return false;
    };
    if parent.kind() == SynKind::Attribute
        && parent
            .field(SynField::Object)
            .is_some_and(|obj| obj.range() == expr.range())
        && let Some(outer_call) = parent.parent()
        && outer_call.kind() == SynKind::Call
        && outer_call
            .field(SynField::Function)
            .is_some_and(|func| func.range() == parent.range())
        && !parent
            .field(SynField::Attribute)
            .is_some_and(|attr| PURE_METHODS.contains(&attr.text()))
    {
        return true;
    }
    if parent.kind() == SynKind::Assignment
        && parent
            .field(SynField::Right)
            .is_some_and(|rhs| rhs.range() == expr.range())
        && let Some(left) = parent
            .field(SynField::Left)
            .filter(|l| l.kind() == SynKind::Identifier)
    {
        let var = left.text();
        let mut inside = Vec::new();
        scope(repeating, &mut inside);
        return inside.iter().any(|node| mutates_var(*node, var));
    }
    false
}

/// Whether `node` mutates `var` in place via attribute/subscript assignment, augmented assignment,
/// deletion, or a non-pure method call.
fn mutates_var(node: PyNode<'_>, var: &str) -> bool {
    match node.kind() {
        SynKind::Assignment => node.field(SynField::Left).is_some_and(|left| {
            matches!(left.kind(), SynKind::Attribute | SynKind::Subscript)
                && root_name(left) == Some(var)
        }),
        SynKind::AugmentedAssignment => node
            .field(SynField::Left)
            .is_some_and(|left| root_name(left) == Some(var)),
        SynKind::DeleteStatement => node.named_children().any(|target| {
            matches!(target.kind(), SynKind::Attribute | SynKind::Subscript)
                && root_name(target) == Some(var)
        }),
        SynKind::Call => {
            let Some(function) = node
                .field(SynField::Function)
                .filter(|f| f.kind() == SynKind::Attribute)
            else {
                return false;
            };
            root_name(function) == Some(var)
                && !called_method_name(node).is_some_and(|name| PURE_METHODS.contains(&name))
        }
        _ => false,
    }
}

/// Local names bound only to a list, dict or set that the function builds itself. A method call
/// on one, such as `seen.append(row)`, changes only that object, which the name writes already
/// track, and no state outside the program.
fn container_locals<'t>(nodes: &[PyNode<'t>]) -> HashSet<&'t str> {
    let mut containers = HashSet::new();
    let mut other = HashSet::new();
    for node in nodes {
        let built = node.kind() == SynKind::Assignment
            && node
                .field(SynField::Left)
                .is_some_and(|left| left.kind() == SynKind::Identifier)
            && node.field(SynField::Right).is_some_and(|right| {
                matches!(
                    right.kind(),
                    SynKind::List
                        | SynKind::Dictionary
                        | SynKind::Set
                        | SynKind::ListComprehension
                        | SynKind::DictionaryComprehension
                        | SynKind::SetComprehension
                )
            });
        for name in writes(*node) {
            if built {
                containers.insert(name);
            } else if !matches!(node.kind(), SynKind::Call | SynKind::ExpressionStatement) {
                other.insert(name);
            }
        }
    }
    containers.retain(|name| !other.contains(name));
    containers
}

/// One function, with the nodes of its own scope.
struct Function<'a, 't> {
    node: PyNode<'t>,
    name: &'t str,
    nodes: Vec<PyNode<'t>>,
    /// Each name the function changes, with the line of the change.
    writes: Vec<(&'t str, usize)>,
    /// Pairs of local names that may refer to the same object (`a = b`, `for a in (b, ...):`).
    aliases: Vec<(&'t str, &'t str)>,
    /// File-level bindings imported from `itertools`.
    itertools_names: &'a HashSet<&'t str>,
    /// What the calls of the file do besides return their value.
    effects: &'a CallEffects<'t>,
    /// Local names mutated in place by subscript, attribute, augmented assignment, or method call.
    mutated_bindings: HashSet<&'t str>,
    /// The calls worth computing once that have no known effect, in source order.
    calls: Vec<PyNode<'t>>,
    /// The lines of the calls that change state outside the program, such as a file write. A
    /// call that is not proven pure may read that state, so its result can differ across them.
    effectful_calls: Vec<PyNode<'t>>,
}

impl<'a, 't> Function<'a, 't> {
    fn new(
        node: PyNode<'t>,
        itertools_names: &'a HashSet<&'t str>,
        effects: &'a CallEffects<'t>,
    ) -> Option<Self> {
        let name = node
            .field(SynField::Name)
            .filter(|_| node.kind() == SynKind::FunctionDefinition)?
            .text();
        let body = node.field(SynField::Body)?;
        let mut nodes = Vec::new();
        scope(body, &mut nodes);
        let writes = (nodes.iter())
            .flat_map(|inner| {
                let mut names = writes(*inner);
                if inner.kind() == SynKind::Call {
                    names.extend(effects.mutated_arg_names(*inner));
                }
                let at = if matches!(inner.kind(), SynKind::Call | SynKind::ExpressionStatement) {
                    inner.end_line()
                } else {
                    inner.line()
                };
                names.into_iter().map(move |name| (name, at))
            })
            .collect();
        let aliases = collect_aliases(&nodes);
        let mutated_bindings = collect_mutated_bindings(&nodes, effects);
        let mut function = Self {
            node,
            name,
            nodes,
            writes,
            aliases,
            itertools_names,
            effects,
            mutated_bindings,
            calls: Vec::new(),
            effectful_calls: Vec::new(),
        };
        let mut containers = container_locals(&function.nodes);
        if let Some(parameters) = function.node.field(SynField::Parameters) {
            for parameter in parameters
                .dfs()
                .filter(|inner| inner.kind() == SynKind::Identifier)
            {
                containers.remove(parameter.text());
            }
        }
        function.effectful_calls = (function.nodes.iter())
            .filter(|node| {
                node.kind() == SynKind::Call
                    && effects.call(**node) == CallEffect::Effectful
                    && !(effects.parts(**node) != CallEffect::Effectful
                        && node
                            .field(SynField::Function)
                            .filter(|function| function.kind() == SynKind::Attribute)
                            .and_then(|function| function.field(SynField::Object))
                            .is_some_and(|object| {
                                object.kind() == SynKind::Identifier
                                    && containers.contains(object.text())
                            }))
            })
            .copied()
            .collect();
        function.calls = (function.nodes.iter())
            .filter(|node| {
                node.kind() == SynKind::Call
                    && pure(**node)
                    && !function.uses_itertools(**node)
                    && !effects.returns_fresh(**node)
                    && effects.call(**node) != CallEffect::Effectful
            })
            .copied()
            .collect();
        Some(function)
    }

    fn uses_itertools(&self, call: PyNode<'t>) -> bool {
        let Some(function) = call.field(SynField::Function) else {
            return false;
        };
        match function.kind() {
            SynKind::Identifier => self.itertools_names.contains(function.text()),
            SynKind::Attribute => {
                root_name(function).is_some_and(|root| self.itertools_names.contains(&root))
            }
            _ => false,
        }
    }

    fn calls(&self) -> impl Iterator<Item = PyNode<'t>> {
        self.calls.iter().copied()
    }

    /// Whether two guard sets contradict on a variable that is not written between them.
    fn guards_contradict(
        &self,
        a: &[GuardFact<'t>],
        b: &[GuardFact<'t>],
        later_line: usize,
    ) -> bool {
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
    fn inside_any(&self, node: PyNode<'t>, kinds: &[SynKind], found: &HashSet<String>) -> bool {
        (node.ancestors())
            .take_while(|above| above.range() != self.node.range())
            .any(|above| kinds.contains(&above.kind()) && found.contains(&one_line(above)))
    }

    /// Lines and byte ranges of the first run of occurrences of one expression with nothing it
    /// reads written in between and not split across mutually exclusive branch arms.
    fn repeated_occurrences(&self, nodes: Vec<PyNode<'t>>) -> Option<Vec<(usize, Range<usize>)>> {
        if nodes.len() < 2 {
            return None;
        }
        let read = self.effects.reads(nodes[0]);
        let mut changed: Vec<usize> = (self.writes.iter())
            .filter(|(name, _)| read.contains(name))
            .map(|(_, line)| *line)
            .collect();
        if nodes[0].kind() == SynKind::Call && self.effects.call(nodes[0]) != CallEffect::Pure {
            changed.extend(self.effectful_calls.iter().map(|call| call.line()));
        }
        let mut runs: Vec<Vec<PyNode<'t>>> = vec![Vec::new()];
        for node in nodes {
            let split = runs
                .last()
                .and_then(|run| run.last())
                .is_some_and(|before| {
                    (changed.iter()).any(|at| before.line() <= *at && *at < node.line())
                });
            if split {
                runs.push(Vec::new());
            }
            runs.last_mut().expect("runs starts with one").push(node);
        }
        runs.into_iter().find_map(|run| {
            let paths: Vec<_> = run.iter().map(|node| arms(*node, self.node)).collect();
            let terms: Vec<_> = run
                .iter()
                .map(|node| terminating_arm_ranges(*node, self.node))
                .collect();
            let guards: Vec<_> = run.iter().map(|node| guards_of(*node, self.node)).collect();
            (0..run.len()).find_map(|first| {
                let items: Vec<(usize, Range<usize>)> = (first..run.len())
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
                                run[*other].line(),
                            ))
                    })
                    .map(|other| (run[other].line(), run[other].range()))
                    .collect();
                (items.len() > 1).then_some(items)
            })
        })
    }

    /// Local names assigned an expression matching `matches`.
    fn assigned_matching(&self, matches: impl Fn(PyNode<'t>) -> bool) -> HashSet<&'t str> {
        let mut names = HashSet::new();
        for node in &self.nodes {
            if node.kind() == SynKind::Assignment
                && let Some(left) = node
                    .field(SynField::Left)
                    .filter(|l| l.kind() == SynKind::Identifier)
                && let Some(right) = node.field(SynField::Right)
                && matches(right)
            {
                names.insert(left.text());
            }
        }
        names
    }

    /// Builds a repeated-call or repeated-mask finding for `text` across `occurrences`.
    fn repeated_finding(
        &self,
        rule: &'static str,
        action: &str,
        text: &str,
        occurrences: &[(usize, Range<usize>)],
    ) -> Finding {
        let lines: Vec<usize> = occurrences.iter().map(|(l, _)| *l).collect();
        let spans: Vec<Range<usize>> = occurrences.iter().map(|(_, r)| r.clone()).collect();
        Finding {
            rule,
            lines: lines.clone(),
            spans,
            message: format!(
                "{} {action} `{}` {} times, on {}, and changes nothing it reads in between.",
                self.name,
                quoted(text),
                lines.len(),
                listed(&lines)
            ),
        }
    }

    /// Whether `call` is directly bound to a local variable that is later mutated in place.
    fn assigned_to_mutated_binding(&self, call: PyNode<'t>) -> bool {
        let mut current = call;
        while let Some(parent) = current.parent() {
            if parent.kind() == SynKind::ParenthesizedExpression {
                current = parent;
                continue;
            }
            match parent.kind() {
                SynKind::Assignment => {
                    if parent
                        .field(SynField::Right)
                        .is_some_and(|right| right.range() == current.range())
                        && let Some(left) = parent.field(SynField::Left)
                    {
                        let mut bound = Vec::new();
                        targets(left, &mut bound);
                        return bound
                            .iter()
                            .any(|name| self.mutated_bindings.contains(name));
                    }
                }
                SynKind::NamedExpression => {
                    if parent
                        .field(SynField::Value)
                        .is_some_and(|value| value.range() == current.range())
                        && let Some(name) = parent.field(SynField::Name)
                    {
                        return root_name(name)
                            .is_some_and(|ident| self.mutated_bindings.contains(&ident));
                    }
                }
                _ => {}
            }
            break;
        }
        false
    }

    /// The calls that the function computes more than once with nothing changed in between.
    fn repeated(&self) -> (Vec<Finding>, HashSet<String>) {
        let mut by_text: std::collections::BTreeMap<String, Vec<PyNode<'t>>> =
            std::collections::BTreeMap::new();
        for call in self.calls() {
            by_text.entry(one_line(call)).or_default().push(call);
        }
        let mut found: Vec<RepeatedGroup> = Vec::new();
        for (text, calls) in by_text {
            if calls
                .iter()
                .any(|call| self.assigned_to_mutated_binding(*call))
            {
                continue;
            }
            if let Some(occurrences) = self.repeated_occurrences(calls) {
                found.push((text, occurrences));
            }
        }
        let texts: HashSet<String> = found.iter().map(|(text, _)| text.clone()).collect();
        let outermost = |text: &str| {
            (self.calls())
                .filter(|call| one_line(*call) == text)
                .any(|call| !self.inside_any(call, &[SynKind::Call], &texts))
        };
        let locals = (found.iter())
            .filter(|(text, _)| outermost(text))
            .map(|(text, occurrences)| {
                self.repeated_finding("repeated-call", "computes", text, occurrences)
            })
            .collect();
        (locals, texts)
    }

    /// Boolean masks and masked subscripts computed more than once with nothing written in
    /// between. Plain integer indexing such as `arr[i]` is left out.
    fn repeated_masks(&self, covered_calls: &HashSet<String>) -> Vec<Finding> {
        let mask_vars = self.assigned_matching(is_mask_expr);
        let mut candidates: Vec<PyNode<'t>> = Vec::new();
        for node in &self.nodes {
            match node.kind() {
                SynKind::Subscript if !is_lhs(*node) => {
                    let Some(idx) = node.field(SynField::Subscript) else {
                        continue;
                    };
                    let fancy = is_mask_expr(idx)
                        || (idx.kind() == SynKind::Identifier && mask_vars.contains(idx.text()))
                        || idx.kind() == SynKind::List;
                    if fancy {
                        candidates.push(*node);
                    }
                }
                SynKind::ComparisonOperator => {
                    let in_mask_use = node
                        .ancestors()
                        .find(|above| above.kind() != SynKind::ParenthesizedExpression)
                        .is_some_and(|parent| {
                            matches!(
                                parent.kind(),
                                SynKind::Subscript
                                    | SynKind::ArgumentList
                                    | SynKind::KeywordArgument
                            )
                        });
                    if in_mask_use {
                        candidates.push(*node);
                    }
                }
                _ => {}
            }
        }
        let mut by_text: std::collections::BTreeMap<String, Vec<PyNode<'t>>> =
            std::collections::BTreeMap::new();
        for node in &candidates {
            by_text.entry(one_line(*node)).or_default().push(*node);
        }
        let mut found: Vec<RepeatedGroup> = Vec::new();
        for (text, nodes) in by_text {
            if let Some(occurrences) = self.repeated_occurrences(nodes) {
                found.push((text, occurrences));
            }
        }
        let mut covered: HashSet<String> = found.iter().map(|(text, _)| text.clone()).collect();
        covered.extend(covered_calls.iter().cloned());
        let kinds = [
            SynKind::Call,
            SynKind::Subscript,
            SynKind::ComparisonOperator,
        ];
        let outermost = |text: &str| {
            (candidates.iter())
                .filter(|node| one_line(**node) == text)
                .any(|node| !self.inside_any(*node, &kinds, &covered))
        };
        (found.iter())
            .filter(|(text, _)| outermost(text))
            .map(|(text, occurrences)| {
                self.repeated_finding(
                    "repeated-mask",
                    "evaluates mask or masked slice",
                    text,
                    occurrences,
                )
            })
            .collect()
    }

    /// The `for` loop or comprehension of this function that repeats `node`. A call in a `raise`
    /// or a `return` ends the loop, so it runs once. A `while` loop waits for something outside
    /// it to change, so a node in it is left out.
    fn loop_around(&self, node: PyNode<'t>) -> Option<PyNode<'t>> {
        let mut below = node;
        for above in node.ancestors() {
            if above.range() == self.node.range() {
                return None;
            }
            if matches!(
                above.kind(),
                SynKind::RaiseStatement | SynKind::ReturnStatement
            ) {
                return None;
            }
            match above.kind() {
                SynKind::ForStatement => {
                    let once = (above.field(SynField::Right))
                        .is_some_and(|right| right.range() == below.range());
                    if !once {
                        return Some(above);
                    }
                }
                SynKind::ListComprehension
                | SynKind::DictionaryComprehension
                | SynKind::SetComprehension
                | SynKind::GeneratorExpression => {
                    let first_iterable = (above.children())
                        .find(|child| child.kind() == SynKind::ForInClause)
                        .and_then(|clause| clause.field(SynField::Right));
                    let in_first_iterable = first_iterable.is_some_and(|iter| within(node, iter));
                    if !in_first_iterable {
                        return Some(above);
                    }
                }
                SynKind::WhileStatement => return None,
                _ => {}
            }
            below = above;
        }
        None
    }

    /// Returns the set of names written anywhere inside `repeating`, cached by its start byte,
    /// closed over callee-mutated arguments and local name aliases.
    fn loop_writes<'c>(
        &self,
        repeating: PyNode<'t>,
        cache: &'c mut HashMap<usize, HashSet<&'t str>>,
    ) -> &'c HashSet<&'t str> {
        cache.entry(repeating.range().start).or_insert_with(|| {
            let mut inside = vec![repeating];
            scope(repeating, &mut inside);
            let mut changed: HashSet<&'t str> = inside
                .iter()
                .flat_map(|node| {
                    let mut names = writes(*node);
                    if node.kind() == SynKind::Call {
                        names.extend(self.effects.mutated_arg_names(*node));
                    }
                    names
                })
                .collect();
            expand_aliases(&mut changed, &self.aliases);
            changed
        })
    }

    /// The calls that a loop or comprehension repeats though it changes nothing they read. A call
    /// with no argument counts only at the end of a chain of calls, as `.mean()` after a
    /// `groupby`, because such a call on a plain name often reads state that the loop changes.
    fn invariant(&self, loop_cache: &mut HashMap<usize, HashSet<&'t str>>) -> Vec<Finding> {
        let mut found: Vec<(PyNode<'t>, usize)> = Vec::new();
        for call in self.calls() {
            let used = call
                .parent()
                .is_none_or(|parent| parent.kind() != SynKind::ExpressionStatement);
            let chained = (call.field(SynField::Function))
                .filter(|function| function.kind() == SynKind::Attribute)
                .and_then(|function| function.field(SynField::Object))
                .is_some_and(|object| {
                    object
                        .dfs()
                        .any(|inner| matches!(inner.kind(), SynKind::Call | SynKind::Subscript))
                });
            let arguments = chained
                || (call.field(SynField::Arguments)).is_some_and(|arguments| {
                    arguments.children().any(xpd_python::PyNode::is_named)
                });
            if !used || !arguments {
                continue;
            }
            let Some(repeating) = self.loop_around(call) else {
                continue;
            };
            if result_mutated_in_loop(call, repeating)
                || (self.effects.call(call) != CallEffect::Pure
                    && self
                        .effectful_calls
                        .iter()
                        .any(|effect| within(*effect, repeating)))
            {
                continue;
            }
            let changed = self.loop_writes(repeating, loop_cache);
            if self.effects.reads(call).is_disjoint(changed) {
                found.push((call, repeating.line()));
            }
        }
        let texts: HashSet<String> = found.iter().map(|(call, _)| one_line(*call)).collect();
        let mut seen = HashSet::new();
        (found.iter())
            .filter(|(call, _)| !self.inside_any(*call, &[SynKind::Call], &texts))
            .filter(|(call, _)| seen.insert(one_line(*call)))
            .map(|(call, repeating)| {
                let text = one_line(*call);
                Finding {
                    rule: "loop-invariant-call",
                    lines: vec![call.line()],
                    spans: vec![call.range()],
                    message: format!(
                        "The loop on line {repeating} of {} computes `{}` on every pass, and changes nothing that the call reads.",
                        self.name,
                        quoted(&text)
                    ),
                }
            })
            .collect()
    }

    /// Full diffs, sorts, argsorts or cumulative sums built only to read one element or a small
    /// head/tail slice.
    fn materialized_for_one(&self) -> Vec<Finding> {
        let mut found = Vec::new();
        for node in &self.nodes {
            if node.kind() == SynKind::Subscript && !is_lhs(*node) {
                let Some(value) = node.field(SynField::Value) else {
                    continue;
                };
                let Some(idx) = node.field(SynField::Subscript) else {
                    continue;
                };
                let idx_text = one_line(idx);
                let reason = if value.kind() == SynKind::Call {
                    match (called_method_name(value), idx_text.as_str()) {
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
                } else if value.kind() == SynKind::Attribute
                    && value
                        .field(SynField::Attribute)
                        .is_some_and(|attr| attr.text() == "iloc")
                    && value.field(SynField::Object).is_some_and(|obj| {
                        obj.kind() == SynKind::Call
                            && called_method_name(obj) == Some("sort_values")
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
                    found.push(self.materialized_finding(*node, &reason));
                }
            } else if node.kind() == SynKind::Call
                && matches!(called_method_name(*node), Some("head" | "tail"))
                && let Some(function) = node.field(SynField::Function)
                && function.kind() == SynKind::Attribute
                && function.field(SynField::Object).is_some_and(|obj| {
                    obj.kind() == SynKind::Call && called_method_name(obj) == Some("sort_values")
                })
                && let Some(args) = node.field(SynField::Arguments)
            {
                let count = args
                    .children()
                    .find(|child| child.is_named())
                    .and_then(|arg| arg.text().parse::<usize>().ok())
                    .unwrap_or(5);
                if count <= 20 {
                    found.push(self.materialized_finding(
                        *node,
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
    fn materialized_finding(&self, node: PyNode<'t>, reason: &str) -> Finding {
        let text = one_line(node);
        Finding {
            rule: "materialized-for-one",
            lines: vec![node.line()],
            spans: vec![node.range()],
            message: format!("`{}` in {} {reason}.", quoted(&text), self.name),
        }
    }

    /// O(n*m) scans inside loops: membership tests against a list, or filtering a whole frame on
    /// every iteration instead of grouping once.
    fn linear_scans(&self, loop_cache: &mut HashMap<usize, HashSet<&'t str>>) -> Vec<Finding> {
        let list_vars = self.assigned_matching(is_list_expr);
        let mut found = Vec::new();
        let mut seen = HashSet::new();
        for node in &self.nodes {
            let kind = node.kind();
            if kind != SynKind::ComparisonOperator && kind != SynKind::Subscript {
                continue;
            }
            if kind == SynKind::ComparisonOperator {
                let has_in = node
                    .children()
                    .any(|child| matches!(child.text(), "in" | "not in"));
                if !has_in {
                    continue;
                }
                let Some(rhs) = node.children().filter(|child| child.is_named()).last() else {
                    continue;
                };
                let linear_literal = rhs.kind() == SynKind::List
                    && rhs.children().filter(|child| child.is_named()).count() >= LINEAR_LIST_LEN;
                let maybe_var = rhs.kind() == SynKind::Identifier && list_vars.contains(rhs.text());
                if !linear_literal && !maybe_var {
                    continue;
                }
                let Some(repeating) = self.loop_around(*node) else {
                    continue;
                };
                let linear_var =
                    maybe_var && !self.loop_writes(repeating, loop_cache).contains(rhs.text());
                if linear_literal || linear_var {
                    let text = one_line(*node);
                    if seen.insert((node.line(), text.clone())) {
                        let evidence = format!(
                            "The loop on line {} of {} tests `{}` against a list on every pass; a set checks membership in constant time.",
                            repeating.line(),
                            self.name,
                            quoted(&text)
                        );
                        found.push(Finding::at("linear-scan-in-loop", *node, evidence));
                    }
                }
            } else if !is_lhs(*node)
                && let Some(value) = node.field(SynField::Value)
                && let Some(idx) = node.field(SynField::Subscript)
                && idx.kind() == SynKind::ComparisonOperator
            {
                let Some(repeating) = self.loop_around(*node) else {
                    continue;
                };
                let frame = if value.kind() == SynKind::Attribute
                    && value
                        .field(SynField::Attribute)
                        .is_some_and(|attr| attr.text() == "loc")
                {
                    value.field(SynField::Object).unwrap_or(value)
                } else {
                    value
                };
                let Some(frame_name) = root_name(frame) else {
                    continue;
                };
                let changed = self.loop_writes(repeating, loop_cache);
                if changed.contains(&frame_name) {
                    continue;
                }
                let filters_self = idx.dfs().any(|inner| {
                    inner.kind() == SynKind::Subscript
                        && inner
                            .field(SynField::Value)
                            .and_then(|v| root_name(v))
                            .is_some_and(|name| name == frame_name)
                });
                let depends_on_loop = !reads(idx).is_disjoint(changed);
                if filters_self && depends_on_loop {
                    let text = one_line(*node);
                    if seen.insert((node.line(), text.clone())) {
                        let evidence = format!(
                            "The loop on line {} of {} filters `{frame_name}` with `{}` on every pass; grouping once avoids rescanning the frame.",
                            repeating.line(),
                            self.name,
                            quoted(&text)
                        );
                        found.push(Finding::at("linear-scan-in-loop", *node, evidence));
                    }
                }
            }
        }
        found
    }
}

/// What the functions of the file of `effects` do again or for nothing. A test repeats a call to say
/// what it checks, so do not ask about a test file.
pub fn findings(effects: &CallEffects<'_>) -> Vec<Finding> {
    let root = effects.root();
    let itertools_names = (root.dfs())
        .flat_map(imports_of)
        .filter(|(_, module)| module == "itertools" || module.starts_with("itertools."))
        .map(|(bound, _)| bound)
        .collect();
    let mut found = Vec::new();
    for node in root.dfs() {
        let Some(function) = Function::new(node, &itertools_names, effects) else {
            continue;
        };
        let mut loop_cache = HashMap::new();
        let (repeated, covered_calls) = function.repeated();
        found.extend(repeated);
        found.extend(function.repeated_masks(&covered_calls));
        found.extend(function.invariant(&mut loop_cache));
        found.extend(function.materialized_for_one());
        found.extend(function.linear_scans(&mut loop_cache));
    }
    found
}
