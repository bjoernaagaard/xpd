//! What the `cvxpy` and `skfolio` rules must know about the code around a match.
//!
//! The YAML of each rule finds a candidate by its shape. A [`Check`] then follows the names of the
//! candidate to their values and drops it unless the problem that it belongs to proves the fault.

use std::collections::BTreeSet;

use xpd_facts::FileFacts;
use xpd_python::query::{
    call_receiver, called_method_name, enclosing_lexical_scope, keyword_arg, local_nodes,
    positional_call_args, python_string_literal,
};
use xpd_python::{PyNode, SynField, SynKind};

/// The proof that one rule needs besides its pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    /// The objective or the constraint breaks the rules of disciplined convex programming.
    NonDcp,
    /// A value of the solved problem is read before its status.
    UncheckedStatus,
    /// The two sides of a constraint name different units.
    UnitMismatch,
    /// The estimator is scored on data that it was fitted on.
    FitOnHoldout,
}

impl Check {
    /// The check of the rule `rule` in the pack `package`, if it has one.
    pub fn of(package: &str, rule: &str) -> Option<Self> {
        match (package, rule) {
            ("cvxpy", "non-dcp-problem") => Some(Self::NonDcp),
            ("cvxpy", "unchecked-solver-status") => Some(Self::UncheckedStatus),
            ("cvxpy", "constraint-unit-mismatch") => Some(Self::UnitMismatch),
            ("skfolio", "skfolio-fit-on-holdout") => Some(Self::FitOnHoldout),
            _ => None,
        }
    }

    /// Whether the code around `node`, which the pattern of the rule matched, proves the fault.
    pub fn holds(self, node: PyNode<'_>, facts: &FileFacts) -> bool {
        let code = Code { facts };
        match self {
            Self::NonDcp => code.breaks_dcp(node),
            Self::UncheckedStatus => code.reads_unchecked_value(node).unwrap_or(false),
            Self::UnitMismatch => code.mixes_units(node).unwrap_or(false),
            Self::FitOnHoldout => code.scores_fitted_data(node).unwrap_or(false),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Curvature {
    Affine,
    Convex,
    Concave,
    Invalid,
}
use Curvature::{Affine, Concave, Convex, Invalid};

const UNITS: &[&str] = &["USD", "EUR", "DKK", "fraction", "percent", "day", "year"];

const SKFOLIO_OPTIMIZERS: &[&str] = &[
    "BenchmarkTracker",
    "DistributionallyRobustCVaR",
    "EqualWeighted",
    "HierarchicalEqualRiskContribution",
    "HierarchicalRiskParity",
    "InverseVolatility",
    "MaximumDiversification",
    "MeanRisk",
    "NestedClustersOptimization",
    "Random",
    "RiskBudgeting",
    "SchurComplementary",
    "StackingOptimization",
];

/// The code of one file, with the values that its names hold.
#[derive(Clone, Copy)]
struct Code<'f> {
    facts: &'f FileFacts,
}

impl Code<'_> {
    /// The value of `node`: what its one assignment in the same scope gives a name, and any other
    /// expression itself.
    fn value(self, node: PyNode<'_>) -> Option<PyNode<'_>> {
        if node.kind() != SynKind::Identifier {
            return Some(node);
        }
        let value = self.facts.assigned_value(&node.range())?;
        node.spanning(&value).next()
    }

    fn called(self, call: PyNode<'_>) -> Option<String> {
        let function = call.field(SynField::Function)?;
        self.facts.qualified_name(&function.range())
    }

    fn calls_cvxpy(self, call: PyNode<'_>, symbol: &str) -> bool {
        self.called(call).is_some_and(|name| {
            (name.strip_prefix("cvxpy."))
                .is_some_and(|path| path.rsplit('.').next() == Some(symbol))
        })
    }

    fn is_skfolio_optimizer(self, call: PyNode<'_>) -> bool {
        self.called(call).is_some_and(|name| {
            name.strip_prefix("skfolio.optimization.")
                .and_then(|path| path.rsplit('.').next())
                .is_some_and(|symbol| SKFOLIO_OPTIMIZERS.contains(&symbol))
        })
    }

    fn objective(self, problem: PyNode<'_>) -> Option<PyNode<'_>> {
        self.value(
            keyword_arg(problem, "objective")
                .or_else(|| positional_call_args(problem).first().copied())?,
        )
    }

    fn constraints(self, problem: PyNode<'_>) -> Option<PyNode<'_>> {
        let given = keyword_arg(problem, "constraints")
            .or_else(|| positional_call_args(problem).get(1).copied())?;
        self.value(given)
            .filter(|list| matches!(list.kind(), SynKind::List | SynKind::Tuple))
    }

    /// The `cvxpy.Problem(...)` that `receiver` holds.
    fn problem(self, receiver: PyNode<'_>) -> Option<PyNode<'_>> {
        self.value(receiver)
            .filter(|value| self.calls_cvxpy(*value, "Problem"))
    }

    /// The unit in the name of a variable or a parameter, as `USD` in `name="cost [USD]"`.
    fn unit(self, leaf: PyNode<'_>) -> Option<String> {
        let leaf = self.value(leaf)?;
        if !self.calls_cvxpy(leaf, "Variable") && !self.calls_cvxpy(leaf, "Parameter") {
            return None;
        }
        let name = python_string_literal(keyword_arg(leaf, "name")?)?;
        let unit = name.strip_suffix(']')?.rsplit_once('[')?.1;
        UNITS.contains(&unit).then(|| unit.to_owned())
    }

    fn mixes_units(self, node: PyNode<'_>) -> Option<bool> {
        let (left, _, right) = comparison(node)?;
        let list = node.parent()?;
        if self.unit(left)? == self.unit(right)? {
            return Some(false);
        }
        let scope = enclosing_lexical_scope(node)?;
        Some(local_nodes(scope).any(|problem| {
            self.calls_cvxpy(problem, "Problem") && self.constraints(problem) == Some(list)
        }))
    }

    fn curvature(self, node: PyNode<'_>) -> Option<Curvature> {
        let value = self.value(node)?;
        let given = positional_call_args(value);
        let Some(argument) = given.first().copied() else {
            let is_scalar_leaf = (self.calls_cvxpy(value, "Variable")
                || self.calls_cvxpy(value, "Parameter"))
                && keyword_arg(value, "shape").is_none();
            return is_scalar_leaf.then_some(Affine);
        };
        let inner = self.curvature(argument)?;
        if self.calls_cvxpy(value, "square") && inner == Affine {
            return Some(Convex);
        }
        if !self.calls_cvxpy(value, "sqrt") {
            return None;
        }
        if inner == Affine {
            return Some(Concave);
        }
        let square = (self.value(argument)).filter(|inner| self.calls_cvxpy(*inner, "square"))?;
        let leaf = self.value(positional_call_args(square).first().copied()?)?;
        let is_free = self.calls_cvxpy(leaf, "Variable")
            && leaf.field(SynField::Arguments).is_some_and(|arguments| {
                arguments.named_children().all(|given| match given.kind() {
                    SynKind::Comment => true,
                    SynKind::KeywordArgument => keyword_name(given) == Some("name"),
                    _ => false,
                })
            });
        is_free.then_some(Invalid)
    }

    fn is_invalid_constraint(self, node: PyNode<'_>) -> bool {
        let is_listed = (node.parent())
            .is_some_and(|around| matches!(around.kind(), SynKind::List | SynKind::Tuple));
        let Some((left, operator, right)) = comparison(node).filter(|_| is_listed) else {
            return false;
        };
        let (Some(left), Some(right)) = (self.curvature(left), self.curvature(right)) else {
            return false;
        };
        match operator {
            "<=" => !matches!(left, Affine | Convex) || !matches!(right, Affine | Concave),
            ">=" => !matches!(left, Affine | Concave) || !matches!(right, Affine | Convex),
            "==" => left != Affine || right != Affine,
            _ => false,
        }
    }

    /// Whether `node` is the wrong way round for the `Minimize` or `Maximize` that takes it.
    fn is_invalid_objective(self, node: PyNode<'_>) -> bool {
        let goal = (node.parent())
            .filter(|around| around.kind() == SynKind::ArgumentList)
            .and_then(PyNode::parent);
        let Some(goal) = goal else {
            return false;
        };
        let minimizes = || self.calls_cvxpy(goal, "Minimize");
        let maximizes = || self.calls_cvxpy(goal, "Maximize");
        match self.curvature(node) {
            Some(Invalid) => minimizes() || maximizes(),
            Some(Concave) => minimizes(),
            Some(Convex) => maximizes(),
            Some(Affine) | None => false,
        }
    }

    fn breaks_dcp(self, node: PyNode<'_>) -> bool {
        let is_invalid = if node.kind() == SynKind::ComparisonOperator {
            self.is_invalid_constraint(node)
        } else {
            self.is_invalid_objective(node)
        };
        if !is_invalid {
            return false;
        }
        let Some(scope) = enclosing_lexical_scope(node) else {
            return false;
        };
        local_nodes(scope)
            .filter(|solve| solves_with_dcp(*solve))
            .filter_map(|solve| self.problem(call_receiver(solve)?))
            .any(|problem| {
                let optimized = (positional_call_args(problem).first().copied())
                    .and_then(|goal| self.value(goal))
                    .and_then(|goal| positional_call_args(goal).first().copied());
                optimized == Some(node)
                    || (self.constraints(problem))
                        .is_some_and(|list| list.named_children().any(|child| child == node))
            })
    }

    fn reads_unchecked_value(self, solve: PyNode<'_>) -> Option<bool> {
        let statement = solve
            .parent()
            .filter(|parent| parent.kind() == SynKind::ExpressionStatement)?;
        if called_method_name(solve)? != "solve" {
            return None;
        }
        let binding = call_receiver(solve)?;
        let name = identifier(binding)?;
        let problem = self.problem(binding)?;
        let variables: BTreeSet<u32> = [self.objective(problem), self.constraints(problem)]
            .into_iter()
            .flatten()
            .flat_map(PyNode::dfs)
            .filter(|leaf| leaf.kind() == SynKind::Identifier)
            .filter_map(|leaf| self.value(leaf))
            .filter(|value| self.calls_cvxpy(*value, "Variable"))
            .map(PyNode::index)
            .collect();
        for node in following_statements(statement).flat_map(PyNode::dfs) {
            let solves_again = node.kind() == SynKind::Call
                && called_method_name(node) == Some("solve")
                && call_receiver(node).and_then(identifier) == Some(name);
            if solves_again || attribute_of(node, "status").and_then(identifier) == Some(name) {
                return None;
            }
            let read = attribute_of(node, "value")
                .filter(|object| object.kind() == SynKind::Identifier)
                .and_then(|object| self.value(object));
            if read.is_some_and(|value| value == problem || variables.contains(&value.index())) {
                return Some(true);
            }
        }
        None
    }

    fn scores_fitted_data(self, fit: PyNode<'_>) -> Option<bool> {
        if called_method_name(fit)? != "fit" {
            return None;
        }
        let target = call_receiver(fit)?;
        if !self.is_skfolio_optimizer(self.value(target)?) {
            return None;
        }
        let data = identifier(positional_call_args(fit).first().copied()?)?;
        let parent = fit.parent()?;
        let (name, statement) = match assignment(parent) {
            Some((left, right)) if right == fit => (identifier(left)?, parent.parent()?),
            Some(_) => return None,
            None => (identifier(target)?, parent),
        };
        if statement.kind() != SynKind::ExpressionStatement {
            return None;
        }
        let mut holdout = None;
        for node in following_statements(statement).flat_map(PyNode::dfs) {
            if let Some((left, right)) = assignment(node) {
                let bound = identifier(left);
                if bound.is_some_and(|own| own == name || own == data || Some(own) == holdout) {
                    return None;
                }
                if self.splits(right, data)
                    && matches!(left.kind(), SynKind::PatternList | SynKind::TuplePattern)
                {
                    holdout = left.named_children().nth(1).and_then(identifier);
                }
            }
            if node.kind() != SynKind::Call
                || call_receiver(node).and_then(identifier) != Some(name)
            {
                continue;
            }
            let given = || (positional_call_args(node).first().copied()).and_then(identifier);
            match called_method_name(node) {
                Some("fit") => return None,
                Some("predict" | "score") if holdout.is_some() && given() == holdout => {
                    return Some(true);
                }
                _ => {}
            }
        }
        None
    }

    /// Whether `call` is `train_test_split(data)`.
    fn splits(self, call: PyNode<'_>, data: &str) -> bool {
        matches!(positional_call_args(call).as_slice(), [only] if identifier(*only) == Some(data))
            && self.called(call).as_deref() == Some("sklearn.model_selection.train_test_split")
    }
}

fn identifier(node: PyNode<'_>) -> Option<&str> {
    (node.kind() == SynKind::Identifier).then(|| node.text())
}

fn keyword_name(argument: PyNode<'_>) -> Option<&str> {
    argument.field(SynField::Name).map(PyNode::text)
}

/// The two sides of `left = right`.
fn assignment(node: PyNode<'_>) -> Option<(PyNode<'_>, PyNode<'_>)> {
    (node.kind() == SynKind::Assignment).then_some(())?;
    node.field(SynField::Left).zip(node.field(SynField::Right))
}

/// The object of `object.name`.
fn attribute_of<'t>(node: PyNode<'t>, name: &str) -> Option<PyNode<'t>> {
    (node.kind() == SynKind::Attribute && node.field(SynField::Attribute)?.text() == name)
        .then(|| node.field(SynField::Object))
        .flatten()
}

pub(crate) fn comparison(node: PyNode<'_>) -> Option<(PyNode<'_>, &str, PyNode<'_>)> {
    if node.kind() != SynKind::ComparisonOperator {
        return None;
    }
    let parts: Vec<_> = (node.children())
        .filter(|child| child.kind() != SynKind::Comment)
        .collect();
    match parts.as_slice() {
        [left, operator, right] => Some((*left, operator.text(), *right)),
        _ => None,
    }
}

/// Whether `solve` is `problem.solve(...)` under the default rules of disciplined convex
/// programming.
fn solves_with_dcp(solve: PyNode<'_>) -> bool {
    called_method_name(solve) == Some("solve")
        && solve.field(SynField::Arguments).is_some_and(|arguments| {
            arguments.named_children().all(|given| {
                given.kind() == SynKind::Comment
                    || match keyword_name(given) {
                        Some("gp" | "qcp") => (given.field(SynField::Value))
                            .is_some_and(|value| value.kind() == SynKind::False),
                        Some(
                            "solver" | "verbose" | "warm_start" | "eps" | "eps_abs" | "eps_rel"
                            | "max_iters",
                        ) => true,
                        _ => false,
                    }
            })
        })
}

/// The statements that run right after `statement`, up to the first one that can branch.
fn following_statements(statement: PyNode<'_>) -> impl Iterator<Item = PyNode<'_>> {
    statement.next_all().take_while(|node| {
        matches!(
            node.kind(),
            SynKind::Comment
                | SynKind::ExpressionStatement
                | SynKind::ReturnStatement
                | SynKind::AssertStatement
        )
    })
}
