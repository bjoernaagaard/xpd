//! Which code of a function can run together: the arms of its branches and what their
//! conditions rule out.

use std::ops::Range;

use xpd_python::query::code_children;
use xpd_python::{PyNode, SynField, SynKind};

use super::one_line;

/// Whether a block node unconditionally terminates control flow on its last statement.
pub(super) fn block_terminates(block: PyNode<'_>) -> bool {
    let Some(last) = code_children(block).last() else {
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
pub(crate) fn terminating_arm_ranges<'t>(
    node: PyNode<'t>,
    function: PyNode<'t>,
) -> Vec<Range<usize>> {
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
pub(super) const TRY_BODY: usize = usize::MAX;

/// The arm of the condition of an `elif`. It runs when no earlier arm did, and any later arm can
/// run after it.
const ELIF_CONDITION: usize = usize::MAX - 1;

/// The arms of the branches around `node` and below `function`, each with the place of its
/// statement. A node in the condition of an `if` is in none of its arms.
pub(crate) fn arms<'t>(node: PyNode<'t>, function: PyNode<'t>) -> Vec<(usize, usize)> {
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
            | SynKind::ExceptClause => {
                let statement = above
                    .parent()
                    .map_or(0, |statement| statement.range().start);
                let arm = if inside(SynField::Condition) {
                    ELIF_CONDITION
                } else {
                    above.range().start
                };
                Some((statement, arm))
            }
            SynKind::ConditionalExpression => {
                let at = code_children(above).position(|child| child.range() == below.range());
                at.filter(|at| *at != 1).map(|at| (above.range().start, at))
            }
            _ => None,
        };
        arms.extend(arm);
        below = above;
    }
    arms
}

/// Whether the later node `b` cannot run after `a`: they are in different arms of one branch, the earlier node lies in the body of
/// a `try` statement that does not hold the later node, or the earlier node lies inside an
/// unconditionally terminating branch arm that does not contain the later node.
pub(crate) fn exclusive(
    a_arms: &[(usize, usize)],
    a_term: &[Range<usize>],
    b_arms: &[(usize, usize)],
    b_range: Range<usize>,
) -> bool {
    let sibling_arm = (a_arms.iter())
        .filter(|(_, arm)| *arm != ELIF_CONDITION)
        .any(|(statement, arm)| {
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

/// Constant literal value parsed from a guard condition for disjoint-branch comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum GuardValue {
    Str(String),
    Int(i128),
    Bool(bool),
    None,
}

/// Simple guard predicate extracted from an `if`/`elif` condition.
#[derive(Debug, Clone)]
pub(super) enum GuardPred {
    Eq(GuardValue),
    Ne(GuardValue),
    In(Vec<GuardValue>),
}

/// One active guard fact constraining `var` on paths through an `if`/`elif` body.
#[derive(Debug, Clone)]
pub(super) struct GuardFact<'t> {
    pub(super) var: String,
    pub(super) root: &'t str,
    pub(super) guard_pos: usize,
    pub(super) pred: GuardPred,
}

pub(super) fn unwrap_parens(node: PyNode<'_>) -> PyNode<'_> {
    let mut cur = node;
    while cur.kind() == SynKind::ParenthesizedExpression {
        let Some(inner) = code_children(cur).next() else {
            break;
        };
        cur = inner;
    }
    cur
}

pub(super) fn parse_guard_literal(node: PyNode<'_>) -> Option<GuardValue> {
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
pub(super) fn parse_guard_literals(node: PyNode<'_>) -> Option<Vec<GuardValue>> {
    let node = unwrap_parens(node);
    if !matches!(node.kind(), SynKind::Set | SynKind::Tuple | SynKind::List) {
        return None;
    }
    let mut values = Vec::new();
    for child in code_children(node) {
        values.push(parse_guard_literal(child)?);
    }
    (!values.is_empty()).then_some(values)
}

/// Extracts `(full_name, root_identifier)` when `node` is a plain identifier or dotted attribute.
pub(super) fn guard_var(node: PyNode<'_>) -> Option<(String, &str)> {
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
pub(super) fn guard_values_disjoint(a: &GuardValue, b: &GuardValue) -> bool {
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
pub(super) fn guard_preds_contradict(a: &GuardPred, b: &GuardPred) -> bool {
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
pub(super) fn extract_condition_guards<'t>(
    cond: PyNode<'t>,
    guard_pos: usize,
    out: &mut Vec<GuardFact<'t>>,
) {
    let cond = unwrap_parens(cond);
    if cond.kind() == SynKind::BooleanOperator {
        if cond
            .field(SynField::Operator)
            .is_some_and(|op| op.text() == "and")
        {
            if let Some(left) = cond.field(SynField::Left) {
                extract_condition_guards(left, guard_pos, out);
            }
            if let Some(right) = cond.field(SynField::Right) {
                extract_condition_guards(right, guard_pos, out);
            }
        }
        return;
    }
    if cond.kind() != SynKind::ComparisonOperator {
        return;
    }
    let named: Vec<_> = code_children(cond).collect();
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
        guard_pos,
        pred,
    }));
}

/// Active `if`/`elif` guard facts enclosing `node` below `function`.
pub(super) fn guards_of<'t>(node: PyNode<'t>, function: PyNode<'t>) -> Vec<GuardFact<'t>> {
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
            extract_condition_guards(cond, cond.range().end, &mut facts);
        }
        below = above;
    }
    facts
}
