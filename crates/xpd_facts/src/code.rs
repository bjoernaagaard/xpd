//! Small questions about Python syntax that the facts ask.

use ruff_python_ast::name::Name;
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{self as ast, Expr, Stmt};
use ruff_text_size::{Ranged, TextSize};

use crate::lattice::Names;

pub(crate) fn keyword<'a>(call: &'a ast::ExprCall, name: &str) -> Option<&'a Expr> {
    call.arguments
        .find_keyword(name)
        .map(|keyword| &keyword.value)
}

/// The argument at `position` among those passed by position. `*args` is not counted.
pub(crate) fn positional(call: &ast::ExprCall, position: usize) -> Option<&Expr> {
    call.arguments
        .args
        .iter()
        .filter(|argument| !argument.is_starred_expr())
        .nth(position)
}

/// Whether the call passes `**options`, which can hold any keyword.
pub(crate) fn passes_options(call: &ast::ExprCall) -> bool {
    call.arguments
        .keywords
        .iter()
        .any(|keyword| keyword.arg.is_none())
}

/// Whether the call passes `*args` or `**options`.
pub(crate) fn passes_splat(call: &ast::ExprCall) -> bool {
    passes_options(call) || call.arguments.args.iter().any(Expr::is_starred_expr)
}

/// Whether the call passes one of the keywords `names`, or could through `**options`.
pub(crate) fn passes(call: &ast::ExprCall, names: &[&str]) -> bool {
    passes_options(call)
        || names.iter().any(|name| {
            keyword(call, name).is_some_and(|value| *name != "inplace" || !is_false(value))
        })
}

/// Whether the call passes `inplace=` with anything but `False`.
pub(crate) fn passes_inplace_keyword(call: &ast::ExprCall) -> bool {
    keyword(call, "inplace").is_some_and(|value| !is_false(value))
}

/// Whether the call may change its receiver in place.
pub(crate) fn passes_inplace(call: &ast::ExprCall) -> bool {
    passes_splat(call) || passes_inplace_keyword(call)
}

pub(crate) fn is_false(expr: &Expr) -> bool {
    matches!(expr, Expr::BooleanLiteral(literal) if !literal.value)
}

pub(crate) fn is_true(expr: &Expr) -> bool {
    matches!(expr, Expr::BooleanLiteral(literal) if literal.value)
}

pub(crate) fn string(expr: &Expr) -> Option<Name> {
    match expr {
        Expr::StringLiteral(literal) => Some(Name::new(literal.value.to_str())),
        _ => None,
    }
}

/// The column names that `expr` spells out: one string, or a list or tuple of strings.
pub(crate) fn column_names(expr: &Expr) -> Option<Names> {
    let elements = match expr {
        Expr::StringLiteral(_) => return string(expr).map(|name| Names::from([name])),
        Expr::List(list) => &list.elts,
        Expr::Tuple(tuple) => &tuple.elts,
        _ => return None,
    };
    let names: Option<Names> = elements.iter().map(string).collect();
    names.filter(|names| !names.is_empty())
}

pub(crate) fn integer(expr: &Expr) -> Option<i64> {
    match expr {
        Expr::NumberLiteral(ast::ExprNumberLiteral {
            value: ast::Number::Int(value),
            ..
        }) => value.as_i64(),
        Expr::UnaryOp(unary) => {
            let value = integer(&unary.operand)?;
            match unary.op {
                ast::UnaryOp::USub => value.checked_neg(),
                ast::UnaryOp::UAdd => Some(value),
                ast::UnaryOp::Invert | ast::UnaryOp::Not => None,
            }
        }
        _ => None,
    }
}

/// The receiver, the name and the call of `receiver.method(...)`.
pub(crate) fn method_call(expr: &Expr) -> Option<(&Expr, &str, &ast::ExprCall)> {
    let call = expr.as_call_expr()?;
    let function = call.func.as_attribute_expr()?;
    Some((&function.value, function.attr.as_str(), call))
}

pub(crate) fn is_name(expr: &Expr, name: &str) -> bool {
    matches!(expr, Expr::Name(own) if own.id == name)
}

/// The blocks of statements directly inside `statement`.
fn blocks(statement: &Stmt) -> Vec<&[Stmt]> {
    match statement {
        Stmt::FunctionDef(function) => vec![&function.body],
        Stmt::ClassDef(class) => vec![&class.body],
        Stmt::For(node) => vec![&node.body, &node.orelse],
        Stmt::While(node) => vec![&node.body, &node.orelse],
        Stmt::With(node) => vec![&node.body],
        Stmt::If(node) => std::iter::once(&*node.body)
            .chain(node.elif_else_clauses.iter().map(|clause| &*clause.body))
            .collect(),
        Stmt::Match(node) => node.cases.iter().map(|case| &*case.body).collect(),
        Stmt::Try(node) => std::iter::once(&*node.body)
            .chain(node.handlers.iter().map(|handler| {
                let ast::ExceptHandler::ExceptHandler(handler) = handler;
                &*handler.body
            }))
            .chain([&*node.orelse, &*node.finalbody])
            .collect(),
        _ => Vec::new(),
    }
}

/// One block that holds a place, with the statement of the block that the place is in.
#[derive(Clone, Copy)]
pub(crate) struct Level<'a> {
    pub(crate) block: &'a [Stmt],
    pub(crate) index: usize,
}

impl<'a> Level<'a> {
    pub(crate) fn statement(self) -> Option<&'a Stmt> {
        self.block.get(self.index)
    }
}

/// The blocks that hold the offset `at`, from the module inwards.
pub(crate) fn levels(module: &[Stmt], at: TextSize) -> Vec<Level<'_>> {
    let mut found = Vec::new();
    let mut open = Some(module);
    while let Some(block) = open {
        let index = block.partition_point(|statement| statement.end() <= at);
        let Some(statement) = block.get(index).filter(|own| own.start() <= at) else {
            break;
        };
        found.push(Level { block, index });
        open = blocks(statement)
            .into_iter()
            .find(|inner| match (inner.first(), inner.last()) {
                (Some(first), Some(last)) => first.start() <= at && at < last.end(),
                _ => false,
            });
    }
    found
}

/// The part of [`levels`] inside the innermost function that holds the place.
pub(crate) fn within_function<'l, 'a>(levels: &'l [Level<'a>]) -> &'l [Level<'a>] {
    let outer = levels
        .iter()
        .take(levels.len().saturating_sub(1))
        .rposition(|level| matches!(level.statement(), Some(Stmt::FunctionDef(_))));
    outer.map_or(levels, |index| &levels[index + 1..])
}

/// The statements that always run before the place and start at or after `since`, nearest first.
pub(crate) fn dominating<'a>(
    levels: &[Level<'a>],
    since: TextSize,
) -> impl Iterator<Item = &'a Stmt> {
    let earlier: Vec<&'a Stmt> = within_function(levels)
        .iter()
        .rev()
        .flat_map(|level| level.block[..level.index].iter().rev())
        .collect();
    earlier
        .into_iter()
        .filter(move |statement| statement.start() >= since)
}

/// Whether running `block` never goes on to the statement after it.
pub(crate) fn always_leaves(block: &[Stmt]) -> bool {
    block.iter().any(|statement| match statement {
        Stmt::Return(_) | Stmt::Raise(_) | Stmt::Break(_) | Stmt::Continue(_) => true,
        Stmt::If(node) => {
            always_leaves(&node.body)
                && node
                    .elif_else_clauses
                    .last()
                    .is_some_and(|clause| clause.test.is_none())
                && node
                    .elif_else_clauses
                    .iter()
                    .all(|clause| always_leaves(&clause.body))
        }
        Stmt::With(node) => always_leaves(&node.body),
        Stmt::Try(node) => {
            always_leaves(&node.finalbody)
                || ((always_leaves(&node.body) || always_leaves(&node.orelse))
                    && node.handlers.iter().all(|handler| {
                        let ast::ExceptHandler::ExceptHandler(handler) = handler;
                        always_leaves(&handler.body)
                    }))
        }
        _ => false,
    })
}

/// The values that a function returns. `None` when a call can end without `return`, or gives an
/// iterator or a coroutine instead.
pub(crate) fn returned(function: &ast::StmtFunctionDef) -> Option<Vec<&Expr>> {
    #[derive(Default)]
    struct Returns<'a> {
        values: Vec<Option<&'a Expr>>,
        yields: bool,
    }
    impl<'a> Visitor<'a> for Returns<'a> {
        fn visit_stmt(&mut self, statement: &'a Stmt) {
            match statement {
                Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
                Stmt::Return(node) => {
                    self.values.push(node.value.as_deref());
                    walk_stmt(self, statement);
                }
                _ => walk_stmt(self, statement),
            }
        }

        fn visit_expr(&mut self, expr: &'a Expr) {
            match expr {
                Expr::Lambda(_) => {}
                Expr::Yield(_) | Expr::YieldFrom(_) => self.yields = true,
                _ => walk_expr(self, expr),
            }
        }
    }
    if function.is_async || !always_leaves(&function.body) {
        return None;
    }
    let mut found = Returns::default();
    found.visit_body(&function.body);
    if found.yields {
        return None;
    }
    found.values.into_iter().collect()
}
