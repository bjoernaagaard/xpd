//! Canonical return expressions and their randomised numeric identity test (dynd/xpd#126).
//!
//! `xpd index` records the normalized return expression of a function (from the
//! `untangle/inline-exported-expression` normalization of dynd/xpd#119) as a small S-expression
//! over its parameters: `$0` is the first parameter, `(+ a b)` a sum, `(* a b)` a product,
//! `(- a)` a negation, `(/ a)` a reciprocal, `(** a b)` a power, and `(exp a)` an elementwise
//! function. `find(duplicates)` evaluates every recorded expression at the same seeded random
//! points and treats two expressions as equal when their values agree at every point where
//! either is defined. That decides `dr * (p - mc) - (p - pc) * qc` and
//! `(dr - qc) * (p - mc) + (pc - mc) * qc` equal without a computer algebra system, and covers
//! division and elementary functions that a polynomial normaliser would not.

use std::fmt::{self, Write as _};

use xpd_rules::workspace::inline_expressions::{PRODUCT, SUM};
use xpd_rules::workspace::inline_helpers::Tree;

/// The most nodes of a recorded return expression. Larger expressions are rarely written twice
/// and cost more to evaluate at every point.
const RETURN_EXPRESSION_NODES: usize = 64;
/// The fewest multiplicative or non-linear operations (a product of two factors, a reciprocal, a
/// power or a call) and distinct parameters of a recorded return expression. Signed sums of
/// parameters such as `a - b` and single products such as `w * h` equal too many unrelated
/// functions to be clone evidence.
const RETURN_EXPRESSION_OPERATIONS: usize = 2;
const RETURN_EXPRESSION_PARAMETERS: usize = 2;
/// How many random points both expressions are evaluated at. The first half draws every
/// parameter from `[0.25, 3)` so that `log` and `sqrt` are defined, the second half from `[-3, 3)`
/// so that `maximum(x, 0)` and `abs(x)` differ from `x`.
const IDENTITY_POINTS: usize = 16;
/// The fewest points at which both expressions must be finite before their agreement counts.
const IDENTITY_DEFINED_POINTS: usize = 8;
/// The relative tolerance of one agreeing value.
const IDENTITY_TOLERANCE: f64 = 1e-9;
/// The seed of the random points, so every run and every pair uses the same points.
const IDENTITY_SEED: u64 = 126;

/// An elementwise function a return expression may call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Function {
    Exp,
    Expm1,
    Log,
    Log1p,
    Log2,
    Log10,
    Sqrt,
    Cbrt,
    Abs,
    Square,
    Sin,
    Cos,
    Tan,
    Sinh,
    Cosh,
    Tanh,
    Arctan,
    Maximum,
    Minimum,
    Hypot,
}

impl Function {
    const ALL: [(Self, &'static str); 20] = [
        (Self::Exp, "exp"),
        (Self::Expm1, "expm1"),
        (Self::Log, "log"),
        (Self::Log1p, "log1p"),
        (Self::Log2, "log2"),
        (Self::Log10, "log10"),
        (Self::Sqrt, "sqrt"),
        (Self::Cbrt, "cbrt"),
        (Self::Abs, "abs"),
        (Self::Square, "square"),
        (Self::Sin, "sin"),
        (Self::Cos, "cos"),
        (Self::Tan, "tan"),
        (Self::Sinh, "sinh"),
        (Self::Cosh, "cosh"),
        (Self::Tanh, "tanh"),
        (Self::Arctan, "arctan"),
        (Self::Maximum, "maximum"),
        (Self::Minimum, "minimum"),
        (Self::Hypot, "hypot"),
    ];

    /// The function a Python callee names, with the arguments it takes.
    fn named(callee: &str) -> Option<(Self, usize)> {
        let canonical = match callee {
            "absolute" | "fabs" => "abs",
            "fmax" | "max" => "maximum",
            "fmin" | "min" => "minimum",
            "atan" => "arctan",
            other => other,
        };
        let function = Self::ALL
            .iter()
            .find(|(_, name)| *name == canonical)
            .map(|(function, _)| *function)?;
        let arity = match function {
            Self::Maximum | Self::Minimum | Self::Hypot => 2,
            _ => 1,
        };
        Some((function, arity))
    }

    fn name(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(function, _)| *function == self)
            .map_or("?", |(_, name)| name)
    }

    fn apply(self, args: &[f64]) -> f64 {
        let x = args.first().copied().unwrap_or(f64::NAN);
        let y = args.get(1).copied().unwrap_or(f64::NAN);
        match self {
            Self::Exp => x.exp(),
            Self::Expm1 => x.exp_m1(),
            Self::Log => x.ln(),
            Self::Log1p => x.ln_1p(),
            Self::Log2 => x.log2(),
            Self::Log10 => x.log10(),
            Self::Sqrt => x.sqrt(),
            Self::Cbrt => x.cbrt(),
            Self::Abs => x.abs(),
            Self::Square => x * x,
            Self::Sin => x.sin(),
            Self::Cos => x.cos(),
            Self::Tan => x.tan(),
            Self::Sinh => x.sinh(),
            Self::Cosh => x.cosh(),
            Self::Tanh => x.tanh(),
            Self::Arctan => x.atan(),
            Self::Maximum => x.max(y),
            Self::Minimum => x.min(y),
            Self::Hypot => x.hypot(y),
        }
    }
}

/// A canonical return expression over the parameters of its function.
#[derive(Debug, Clone, PartialEq)]
enum Expr {
    Parameter(usize),
    Constant(f64),
    Sum(Vec<Self>),
    Product(Vec<Self>),
    Negate(Box<Self>),
    Reciprocal(Box<Self>),
    Power(Box<Self>, Box<Self>),
    Call(Function, Vec<Self>),
}

impl fmt::Display for Expr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let list = |f: &mut fmt::Formatter<'_>, head: &str, items: &[&Self]| {
            f.write_char('(')?;
            f.write_str(head)?;
            for item in items {
                write!(f, " {item}")?;
            }
            f.write_char(')')
        };
        match self {
            Self::Parameter(at) => write!(f, "${at}"),
            Self::Constant(value) => write!(f, "{value:?}"),
            Self::Sum(terms) => list(f, "+", &terms.iter().collect::<Vec<_>>()),
            Self::Product(factors) => list(f, "*", &factors.iter().collect::<Vec<_>>()),
            Self::Negate(inner) => list(f, "-", &[inner]),
            Self::Reciprocal(inner) => list(f, "/", &[inner]),
            Self::Power(base, exponent) => list(f, "**", &[base, exponent]),
            Self::Call(function, args) => {
                list(f, function.name(), &args.iter().collect::<Vec<_>>())
            }
        }
    }
}

impl Expr {
    fn size(&self) -> usize {
        match self {
            Self::Parameter(_) | Self::Constant(_) => 1,
            Self::Sum(items) | Self::Product(items) | Self::Call(_, items) => {
                1 + items.iter().map(Self::size).sum::<usize>()
            }
            Self::Negate(inner) | Self::Reciprocal(inner) => 1 + inner.size(),
            Self::Power(base, exponent) => 1 + base.size() + exponent.size(),
        }
    }

    /// The products of two factors, reciprocals, powers and calls of the expression.
    fn operations(&self) -> usize {
        match self {
            Self::Parameter(_) | Self::Constant(_) => 0,
            Self::Sum(items) => items.iter().map(Self::operations).sum::<usize>(),
            Self::Product(items) => {
                items.len().saturating_sub(1) + items.iter().map(Self::operations).sum::<usize>()
            }
            Self::Call(_, items) => 1 + items.iter().map(Self::operations).sum::<usize>(),
            Self::Negate(inner) => inner.operations(),
            Self::Reciprocal(inner) => 1 + inner.operations(),
            Self::Power(base, exponent) => 1 + base.operations() + exponent.operations(),
        }
    }

    fn parameters(&self, out: &mut Vec<usize>) {
        match self {
            Self::Parameter(at) => {
                if !out.contains(at) {
                    out.push(*at);
                }
            }
            Self::Constant(_) => {}
            Self::Sum(items) | Self::Product(items) | Self::Call(_, items) => {
                for item in items {
                    item.parameters(out);
                }
            }
            Self::Negate(inner) | Self::Reciprocal(inner) => inner.parameters(out),
            Self::Power(base, exponent) => {
                base.parameters(out);
                exponent.parameters(out);
            }
        }
    }

    fn evaluate(&self, point: &[f64]) -> f64 {
        match self {
            Self::Parameter(at) => point.get(*at).copied().unwrap_or(f64::NAN),
            Self::Constant(value) => *value,
            Self::Sum(terms) => terms.iter().map(|t| t.evaluate(point)).sum(),
            Self::Product(factors) => factors.iter().map(|f| f.evaluate(point)).product(),
            Self::Negate(inner) => -inner.evaluate(point),
            Self::Reciprocal(inner) => 1.0 / inner.evaluate(point),
            Self::Power(base, exponent) => base.evaluate(point).powf(exponent.evaluate(point)),
            Self::Call(function, args) => {
                let values: Vec<f64> = args.iter().map(|a| a.evaluate(point)).collect();
                function.apply(&values)
            }
        }
    }

    /// Sorts the terms of sums and products by their text, so equal source orders give one text.
    fn sorted(self) -> Self {
        let sort = |items: Vec<Self>| {
            let mut items: Vec<Self> = items.into_iter().map(Self::sorted).collect();
            items.sort_by_cached_key(ToString::to_string);
            items
        };
        match self {
            Self::Sum(items) => Self::Sum(sort(items)),
            Self::Product(items) => Self::Product(sort(items)),
            Self::Call(function, args) => {
                Self::Call(function, args.into_iter().map(Self::sorted).collect())
            }
            Self::Negate(inner) => Self::Negate(Box::new(inner.sorted())),
            Self::Reciprocal(inner) => Self::Reciprocal(Box::new(inner.sorted())),
            Self::Power(base, exponent) => {
                Self::Power(Box::new(base.sorted()), Box::new(exponent.sorted()))
            }
            leaf => leaf,
        }
    }
}

/// Module aliases whose attributes name the functions and constants above.
const NUMERIC_NAMESPACES: &[&str] = &["np", "numpy", "math", "cmath", "special", "scipy"];

fn leaf_name(tree: &Tree) -> Option<&str> {
    match tree {
        Tree::Leaf(text) => Some(text),
        _ => None,
    }
}

/// The callee name of a call or attribute `np.exp`, when it is a bare name or a numeric
/// namespace attribute.
fn numeric_name(tree: &Tree) -> Option<&str> {
    match tree {
        Tree::Leaf(name) => Some(name),
        Tree::Node { kind, children, .. } if kind == "attribute" => {
            let object = children.first().and_then(leaf_name)?;
            NUMERIC_NAMESPACES
                .contains(&object)
                .then(|| children.last().and_then(leaf_name))
                .flatten()
        }
        _ => None,
    }
}

fn literal(text: &str) -> Option<f64> {
    let digits = text.replace('_', "");
    if digits.ends_with(['j', 'J']) {
        return None;
    }
    digits.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn constant(name: &str) -> Option<f64> {
    match name {
        "pi" => Some(std::f64::consts::PI),
        "e" => Some(std::f64::consts::E),
        "tau" => Some(std::f64::consts::TAU),
        _ => None,
    }
}

/// The expression of a normalized tree, or `None` when it reads anything other than its
/// parameters, numeric literals, arithmetic and the elementwise functions above.
fn from_tree(tree: &Tree) -> Option<Expr> {
    let (kind, children) = match tree {
        Tree::Hole(at) => return Some(Expr::Parameter(*at)),
        Tree::Leaf(text) => return literal(text).map(Expr::Constant),
        Tree::Node { kind, children, .. } => (kind.as_str(), children.as_slice()),
    };
    let all = |items: &[Tree]| items.iter().map(from_tree).collect::<Option<Vec<_>>>();
    match kind {
        SUM => all(children).map(Expr::Sum),
        PRODUCT => all(children).map(Expr::Product),
        "neg" => match children {
            [only] => from_tree(only).map(|e| Expr::Negate(Box::new(e))),
            _ => None,
        },
        "inv" => match children {
            [only] => from_tree(only).map(|e| Expr::Reciprocal(Box::new(e))),
            _ => None,
        },
        "unary_operator" => match children {
            [Tree::Leaf(op), only] if op == "+" => from_tree(only),
            _ => None,
        },
        "binary_operator" => match children {
            [base, Tree::Leaf(op), exponent] if op == "**" => Some(Expr::Power(
                Box::new(from_tree(base)?),
                Box::new(from_tree(exponent)?),
            )),
            _ => None,
        },
        "attribute" => numeric_name(tree).and_then(constant).map(Expr::Constant),
        "call" => {
            let [callee, arguments] = children else {
                return None;
            };
            let name = numeric_name(callee)?;
            let Tree::Node {
                kind: list_kind,
                children: list,
                ..
            } = arguments
            else {
                return None;
            };
            if list_kind != "argument_list" {
                return None;
            }
            let args: Vec<&Tree> = list
                .iter()
                .filter(|a| !matches!(leaf_name(a), Some("(" | ")")))
                .collect();
            if name == "pow" || name == "power" {
                return match args.as_slice() {
                    [base, exponent] => Some(Expr::Power(
                        Box::new(from_tree(base)?),
                        Box::new(from_tree(exponent)?),
                    )),
                    _ => None,
                };
            }
            let (function, arity) = Function::named(name)?;
            (args.len() == arity)
                .then(|| args.into_iter().map(from_tree).collect::<Option<Vec<_>>>())
                .flatten()
                .map(|args| Expr::Call(function, args))
        }
        unordered if unordered.starts_with("unordered:") => {
            let (name, args) = children.split_first()?;
            let (function, arity) = Function::named(leaf_name(name)?)?;
            (args.len() == arity)
                .then(|| all(args))
                .flatten()
                .map(|args| Expr::Call(function, args))
        }
        _ => None,
    }
}

/// The canonical return expression of a function with its normalized return `tree`, when it
/// is small, does enough work and reads at least two parameters.
pub(crate) fn canonical_return_expression(tree: &Tree) -> Option<String> {
    let expr = from_tree(tree)?.sorted();
    let mut read = Vec::new();
    expr.parameters(&mut read);
    (expr.size() <= RETURN_EXPRESSION_NODES
        && expr.operations() >= RETURN_EXPRESSION_OPERATIONS
        && read.len() >= RETURN_EXPRESSION_PARAMETERS)
        .then(|| expr.to_string())
}

fn parse(text: &str) -> Option<Expr> {
    let tokens: Vec<&str> = text
        .split_inclusive(['(', ')', ' '])
        .flat_map(|chunk| {
            if let Some(body) = chunk.strip_suffix('(') {
                [body, "("]
            } else if let Some(body) = chunk.strip_suffix(')') {
                [body, ")"]
            } else if let Some(body) = chunk.strip_suffix(' ') {
                [body, ""]
            } else {
                [chunk, ""]
            }
        })
        .filter(|token| !token.is_empty())
        .collect();
    let mut at = 0;
    let expr = parse_at(&tokens, &mut at)?;
    (at == tokens.len()).then_some(expr)
}

fn parse_at(tokens: &[&str], at: &mut usize) -> Option<Expr> {
    let token = *tokens.get(*at)?;
    *at += 1;
    if token != "(" {
        if let Some(index) = token.strip_prefix('$') {
            return index.parse().ok().map(Expr::Parameter);
        }
        return token.parse().ok().map(Expr::Constant);
    }
    let head = *tokens.get(*at)?;
    *at += 1;
    let mut items = Vec::new();
    while *tokens.get(*at)? != ")" {
        items.push(parse_at(tokens, at)?);
    }
    *at += 1;
    let one = |mut items: Vec<Expr>| (items.len() == 1).then(|| Box::new(items.remove(0)));
    match head {
        "+" => Some(Expr::Sum(items)),
        "*" => Some(Expr::Product(items)),
        "-" => one(items).map(Expr::Negate),
        "/" => one(items).map(Expr::Reciprocal),
        "**" => match <[Expr; 2]>::try_from(items) {
            Ok([base, exponent]) => Some(Expr::Power(Box::new(base), Box::new(exponent))),
            Err(_) => None,
        },
        name => {
            let (function, arity) = Function::named(name)?;
            (items.len() == arity).then_some(Expr::Call(function, items))
        }
    }
}

/// The seeded random points shared by every expression with up to `parameters` parameters.
fn identity_points(parameters: usize) -> Vec<Vec<f64>> {
    let mut rng = fastrand::Rng::with_seed(IDENTITY_SEED);
    (0..IDENTITY_POINTS)
        .map(|point| {
            let (low, high) = if point < IDENTITY_POINTS / 2 {
                (0.25, 3.0)
            } else {
                (-3.0, 3.0)
            };
            (0..parameters)
                .map(|_| low + (high - low) * rng.f64())
                .collect()
        })
        .collect()
}

/// The values of recorded return expressions at the shared random points, one per symbol.
pub(crate) struct ReturnValues {
    values: Vec<Option<Vec<f64>>>,
}

impl ReturnValues {
    /// Evaluates each symbol's recorded expression, parsed from the sidecar.
    pub(crate) fn new<'e>(expressions: impl Iterator<Item = Option<&'e str>>) -> Self {
        let parsed: Vec<Option<Expr>> = expressions.map(|text| text.and_then(parse)).collect();
        let mut widest = Vec::new();
        for expr in parsed.iter().flatten() {
            expr.parameters(&mut widest);
        }
        let points = identity_points(widest.iter().max().map_or(0, |at| at + 1));
        let values = parsed
            .into_iter()
            .map(|expr| {
                let expr = expr?;
                let values: Vec<f64> = points.iter().map(|p| expr.evaluate(p)).collect();
                values.iter().any(|v| v.is_finite()).then_some(values)
            })
            .collect();
        Self { values }
    }

    /// Whether the return expressions of symbols `i` and `j` agree at every random point where
    /// either is defined, and both are defined at enough points.
    pub(crate) fn equal(&self, i: usize, j: usize) -> bool {
        let (Some(left), Some(right)) = (&self.values[i], &self.values[j]) else {
            return false;
        };
        let mut defined = 0;
        for (&a, &b) in left.iter().zip(right) {
            match (a.is_finite(), b.is_finite()) {
                (true, true) => {
                    let scale = a.abs().max(b.abs()).max(1.0);
                    if (a - b).abs() > IDENTITY_TOLERANCE * scale {
                        return false;
                    }
                    defined += 1;
                }
                (false, false) => {}
                _ => return false,
            }
        }
        defined >= IDENTITY_DEFINED_POINTS
    }
}

#[cfg(test)]
mod tests {
    use super::{ReturnValues, parse};

    #[test]
    fn parse_ignores_multibyte_corrupt_expressions_without_panicking() {
        for bad in ["", "é", "(+ $0 é)", "😀", "fooé"] {
            assert!(parse(bad).is_none(), "expected None for {bad:?}");
        }
        let values =
            ReturnValues::new([Some("é"), Some("(+ $0 $1)"), Some("(+ $1 $0)")].into_iter());
        assert!(!values.equal(0, 1));
        assert!(values.equal(1, 2));
    }
}
