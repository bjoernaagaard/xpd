//! What arithmetic, `NumPy` and a few built-in functions make from numbers and arrays.

use std::cell::OnceCell;

use ruff_python_ast::{self as ast, Expr, Operator};
use xpd_models::{ArrayTransfer, Dtype, DtypeRule, Flag, NdimRule};

use crate::code;
use crate::eval::Eval;
use crate::lattice::{ArrayFact, DomainFact, dtype_satisfies};

fn dtype_of(expr: &Expr) -> Option<Dtype> {
    match expr {
        Expr::StringLiteral(literal) => dtype_named(literal.value.to_str()),
        Expr::Name(name) => dtype_named(&name.id),
        Expr::Attribute(attribute) => dtype_named(&attribute.attr),
        _ => None,
    }
}

fn dtype_named(name: &str) -> Option<Dtype> {
    match name {
        "bool" | "bool_" => Some(Dtype::Bool),
        "int" | "int8" | "int16" | "int32" | "int64" | "uint8" | "uint16" | "uint32" | "uint64"
        | "intp" | "uintp" | "integer" | "i1" | "i2" | "i4" | "i8" | "u1" | "u2" | "u4" | "u8" => {
            Some(Dtype::Int)
        }
        "float" | "float64" | "double" | "f8" => Some(Dtype::Float64),
        "float16" | "float32" | "single" | "floating" | "f2" | "f4" => Some(Dtype::RealFloat),
        _ => None,
    }
}

fn arithmetic(left: Option<Dtype>, right: Option<Dtype>, divides: bool) -> Option<Dtype> {
    use Dtype::{Bool, Float64, Int, Real, RealFloat};
    match (left?, right?) {
        (Bool, _) | (_, Bool) => None,
        (Float64, Float64 | Int) | (Int, Float64) => Some(Float64),
        (RealFloat | Float64, _) | (_, RealFloat | Float64) => Some(RealFloat),
        (Int, Int) => Some(if divides { Float64 } else { Int }),
        (Real, _) | (_, Real) => Some(Real),
    }
}

fn promote(dtype: Option<Dtype>) -> Option<Dtype> {
    match dtype {
        Some(Dtype::Float64) => Some(Dtype::Float64),
        Some(Dtype::RealFloat | Dtype::Int | Dtype::Real) => Some(Dtype::RealFloat),
        Some(Dtype::Bool) | None => None,
    }
}

fn broadcast(left: Option<u8>, right: Option<u8>) -> Option<u8> {
    match (left?, right?) {
        (own, 0) | (0, own) => Some(own),
        (first, second) if first == second => Some(first),
        _ => None,
    }
}

fn shape_ndim(shape: &Expr) -> Option<u8> {
    match shape {
        Expr::Tuple(tuple) => u8::try_from(tuple.elts.len()).ok(),
        Expr::List(list) => u8::try_from(list.elts.len()).ok(),
        Expr::NumberLiteral(ast::ExprNumberLiteral {
            value: ast::Number::Int(_),
            ..
        })
        | Expr::Name(_)
        | Expr::BinOp(_)
        | Expr::Attribute(_)
        | Expr::Call(_) => Some(1),
        _ => None,
    }
}

fn literal_ndim(literal: &Expr) -> Option<u8> {
    let elements = match literal {
        Expr::List(list) => &list.elts,
        Expr::Tuple(tuple) => &tuple.elts,
        _ => return None,
    };
    match elements.first()? {
        nested @ (Expr::List(_) | Expr::Tuple(_)) => literal_ndim(nested)?.checked_add(1),
        _ => Some(1),
    }
}

impl Eval<'_> {
    pub(crate) fn unary(&self, operation: &ast::ExprUnaryOp) -> DomainFact {
        let operand = self.fact(&operation.operand);
        let array = operand.array();
        match operation.op {
            ast::UnaryOp::Not => ArrayFact {
                array: array.array,
                dtype: Some(Dtype::Bool),
                finite: true,
                ..ArrayFact::default()
            }
            .into(),
            ast::UnaryOp::Invert if array.dtype == Some(Dtype::Bool) => operand,
            ast::UnaryOp::UAdd | ast::UnaryOp::USub
                if array
                    .dtype
                    .is_some_and(|dtype| dtype_satisfies(dtype, Dtype::Real)) =>
            {
                operand
            }
            _ if operand == DomainFact::Bottom => DomainFact::Bottom,
            _ => DomainFact::Unknown,
        }
    }

    pub(crate) fn binary(&self, operation: &ast::ExprBinOp) -> DomainFact {
        let (left, right) = (self.fact(&operation.left), self.fact(&operation.right));
        if left == DomainFact::Bottom || right == DomainFact::Bottom {
            return DomainFact::Bottom;
        }
        let (left, right) = (left.array(), right.array());
        let array = left.array || right.array;
        match operation.op {
            Operator::BitAnd | Operator::BitOr | Operator::BitXor => {
                if left.dtype != Some(Dtype::Bool) || right.dtype != Some(Dtype::Bool) {
                    return DomainFact::Unknown;
                }
                ArrayFact {
                    array,
                    dtype: Some(Dtype::Bool),
                    ndim: broadcast(left.ndim, right.ndim),
                    finite: true,
                    ..ArrayFact::default()
                }
                .into()
            }
            Operator::MatMult => ArrayFact {
                array,
                dtype: arithmetic(left.dtype, right.dtype, false),
                ndim: match (left.ndim, right.ndim) {
                    (Some(2), Some(2)) => Some(2),
                    (Some(2), Some(1)) | (Some(1), Some(2)) => Some(1),
                    (Some(1), Some(1)) => Some(0),
                    _ => None,
                },
                finite: left.finite && right.finite,
                ..ArrayFact::default()
            }
            .into(),
            Operator::Add
            | Operator::Sub
            | Operator::Mult
            | Operator::Div
            | Operator::Pow
            | Operator::Mod
            | Operator::FloorDiv => {
                let repeats = |sequence: ArrayFact, count: ArrayFact| {
                    sequence.sequence && !sequence.array && count.dtype == Some(Dtype::Int)
                };
                if operation.op == Operator::Mult && (repeats(left, right) || repeats(right, left))
                {
                    return ArrayFact::sequence().into();
                }
                ArrayFact {
                    array,
                    sequence: array,
                    dtype: arithmetic(left.dtype, right.dtype, operation.op == Operator::Div),
                    ndim: broadcast(left.ndim, right.ndim),
                    finite: left.finite
                        && right.finite
                        && matches!(operation.op, Operator::Add | Operator::Sub | Operator::Mult),
                }
                .into()
            }
            Operator::LShift | Operator::RShift => DomainFact::Unknown,
        }
    }

    /// What `array[index]` holds: an element of an array of one dimension, or a part of an array.
    pub(crate) fn array_element(&self, array: ArrayFact, index: &Expr) -> ArrayFact {
        if !array.array {
            return ArrayFact::default();
        }
        let by_number = array.ndim == Some(1) && !index.is_slice_expr() && {
            let index = self.array_of(index);
            !index.array && index.dtype == Some(Dtype::Int) && index.ndim == Some(0)
        };
        ArrayFact {
            array: !by_number,
            sequence: false,
            dtype: array.dtype,
            ndim: by_number.then_some(0),
            finite: array.finite,
        }
    }

    pub(crate) fn builtin_call(&self, call: &ast::ExprCall) -> DomainFact {
        let Expr::Name(name) = &*call.func else {
            return DomainFact::Unknown;
        };
        match name.id.as_str() {
            "tuple" | "list" => ArrayFact::sequence().into(),
            "int" | "len" => ArrayFact::scalar(Dtype::Int, true).into(),
            "float" => ArrayFact::scalar(Dtype::Float64, false).into(),
            "min" | "max" => self.min_or_max(call).into(),
            "bytes" | "dict" | "frozenset" | "repr" | "set" | "str" => DomainFact::Other,
            _ => DomainFact::Unknown,
        }
    }

    fn min_or_max(&self, call: &ast::ExprCall) -> ArrayFact {
        let mut joined: Option<Dtype> = None;
        for argument in &call.arguments.args {
            let fact = self.array_of(argument);
            let real = fact
                .dtype
                .filter(|dtype| dtype_satisfies(*dtype, Dtype::Real));
            let Some(dtype) = real.filter(|_| fact.ndim == Some(0)) else {
                return ArrayFact::default();
            };
            joined = Some(match joined {
                None => dtype,
                Some(own) => arithmetic(Some(own), Some(dtype), false).unwrap_or(Dtype::Real),
            });
        }
        if !call.arguments.keywords.is_empty() {
            return ArrayFact::default();
        }
        joined.map_or_else(ArrayFact::default, |dtype| ArrayFact::scalar(dtype, false))
    }

    pub(crate) fn transfer(
        &self,
        model: &ArrayTransfer,
        call: &ast::ExprCall,
        receiver: Option<ArrayFact>,
    ) -> ArrayFact {
        let arg = |position: usize| {
            code::positional(call, position)
                .map_or_else(ArrayFact::default, |expr| self.array_of(expr))
        };
        let first_cell = OnceCell::new();
        let first = || *first_cell.get_or_init(|| receiver.unwrap_or_else(|| arg(0)));
        if model.requires_ndim.is_some() && first().ndim != model.requires_ndim {
            return ArrayFact::default();
        }
        let second_cell = OnceCell::new();
        let second = || *second_cell.get_or_init(|| arg(1));
        let splat = code::passes_splat(call);
        let clip_cell = OnceCell::new();
        let clip = || {
            clip_cell
                .get_or_init(|| {
                    let mut args = Vec::with_capacity(4);
                    let first_arg = if receiver.is_some() || code::positional(call, 0).is_some() {
                        first()
                    } else {
                        code::keyword(call, "a")
                            .map_or_else(ArrayFact::default, |expr| self.array_of(expr))
                    };
                    args.push(first_arg);
                    if let Some(expr) = code::positional(call, 1) {
                        if !expr.is_none_literal_expr() {
                            args.push(second());
                        }
                    } else if let Some(expr) = code::keyword(call, "a_min")
                        .or_else(|| code::keyword(call, "min"))
                        .filter(|expr| !expr.is_none_literal_expr())
                    {
                        args.push(self.array_of(expr));
                    }
                    let max = code::positional(call, 2)
                        .or_else(|| code::keyword(call, "a_max"))
                        .or_else(|| code::keyword(call, "max"));
                    if let Some(expr) = max.filter(|expr| !expr.is_none_literal_expr()) {
                        args.push(self.array_of(expr));
                    }
                    if splat {
                        args.push(ArrayFact::default());
                    }
                    args
                })
                .as_slice()
        };
        let named = code::keyword(call, "dtype").and_then(dtype_of);
        let dtype = if model.dtype_keyword && named.is_some() {
            named
        } else {
            match model.dtype {
                DtypeRule::Is(dtype) => Some(dtype),
                DtypeRule::Argument => first().dtype,
                DtypeRule::Promoted => promote(first().dtype),
                DtypeRule::Fill => second().dtype,
                DtypeRule::BothArguments => (!splat)
                    .then(|| arithmetic(first().dtype, second().dtype, false))
                    .flatten(),
                DtypeRule::PromotedBoth => (!splat)
                    .then(|| promote(arithmetic(first().dtype, second().dtype, false)))
                    .flatten(),
                DtypeRule::Clip => clip()
                    .iter()
                    .map(|fact| fact.dtype)
                    .reduce(|left, right| arithmetic(left, right, false))
                    .flatten(),
                DtypeRule::Cast => code::positional(call, 0).and_then(dtype_of),
                DtypeRule::Keyword if named.is_none() => return ArrayFact::default(),
                DtypeRule::Keyword => named,
            }
        };
        let shape = || code::positional(call, 0).and_then(shape_ndim);
        let ndim = match model.ndim {
            NdimRule::Is(ndim) => Some(ndim),
            NdimRule::Argument => first().ndim,
            NdimRule::SecondArgument => second().ndim,
            NdimRule::BothArguments => (!splat)
                .then(|| broadcast(first().ndim, second().ndim))
                .flatten(),
            NdimRule::Clip => clip()
                .iter()
                .map(|fact| fact.ndim)
                .reduce(broadcast)
                .flatten(),
            NdimRule::ArgumentOrMatrix => first().ndim.or(Some(2)),
            NdimRule::Shape => shape(),
            NdimRule::FlatWithoutAxis => match code::keyword(call, "axis") {
                None => Some(1),
                Some(_) => first().ndim,
            },
            NdimRule::Literal => (code::positional(call, 0))
                .and_then(literal_ndim)
                .or_else(|| first().ndim),
        };
        let flag = |rule, own: fn(ArrayFact) -> bool| match rule {
            Flag::Always => true,
            Flag::Never => false,
            Flag::Argument => own(first()),
            Flag::BothArguments => own(first()) || own(second()),
            Flag::Clip => clip().iter().copied().any(own),
            Flag::Shape => shape().is_some(),
        };
        ArrayFact {
            array: flag(model.array, |fact| fact.array),
            sequence: flag(model.sequence, |fact| fact.sequence),
            dtype,
            ndim,
            finite: flag(model.finite, |fact| fact.finite),
        }
    }

    pub(crate) fn array_hint(hint: &ast::ExprSubscript) -> ArrayFact {
        let name = match &*hint.value {
            Expr::Name(name) => name.id.as_str(),
            Expr::Attribute(attribute) => attribute.attr.as_str(),
            _ => return ArrayFact::default(),
        };
        let element = match &*hint.slice {
            Expr::Tuple(tuple) => tuple.elts.first(),
            element => Some(element),
        };
        let dtype = element.and_then(dtype_of);
        match name {
            "NDArray" => ArrayFact {
                array: true,
                sequence: true,
                dtype,
                ..ArrayFact::default()
            },
            "tuple" | "list" | "Sequence" => ArrayFact {
                dtype,
                ..ArrayFact::sequence()
            },
            _ => ArrayFact::default(),
        }
    }
}

pub(crate) fn is_pure(eval: &Eval<'_>, expr: &Expr) -> bool {
    use xpd_models::sets::numpy::{ELEMENTWISE, PREDICATES};
    let all = |parts: &[Expr]| parts.iter().all(|part| is_pure(eval, part));
    match expr {
        Expr::Name(_)
        | Expr::NumberLiteral(_)
        | Expr::BooleanLiteral(_)
        | Expr::NoneLiteral(_)
        | Expr::StringLiteral(_)
        | Expr::BytesLiteral(_) => true,
        Expr::UnaryOp(operation) => is_pure(eval, &operation.operand),
        Expr::BinOp(operation) => is_pure(eval, &operation.left) && is_pure(eval, &operation.right),
        Expr::Compare(comparison) => all(&comparison.operands),
        Expr::BoolOp(operation) => all(&operation.values),
        Expr::Tuple(tuple) => all(&tuple.elts),
        Expr::List(list) => all(&list.elts),
        Expr::Slice(slice) => [&slice.lower, &slice.upper, &slice.step]
            .into_iter()
            .flatten()
            .all(|part| is_pure(eval, part)),
        Expr::Attribute(attribute) => is_pure(eval, &attribute.value),
        Expr::Subscript(subscript) => {
            is_pure(eval, &subscript.value) && is_pure(eval, &subscript.slice)
        }
        Expr::Call(call) => {
            let crate::eval::Callee::Library(path) = eval.callee(&call.func) else {
                return false;
            };
            let Some(name) = path.strip_prefix("numpy.") else {
                return false;
            };
            (ELEMENTWISE.contains(&name) || PREDICATES.contains(&name) || name == "where")
                && all(&call.arguments.args)
                && call
                    .arguments
                    .keywords
                    .iter()
                    .all(|keyword| is_pure(eval, &keyword.value))
        }
        _ => false,
    }
}
