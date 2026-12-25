//! What a check that stops the program proves about the code after it.

use ruff_python_ast::name::Name;
use ruff_python_ast::{self as ast, CmpOp, Expr, Stmt};
use ruff_text_size::{Ranged, TextSize};
use xpd_models::Library;
use xpd_python::Source;

use crate::code::{self, Level};
use crate::eval::Eval;
use crate::lattice::{ArrayFact, DomainFact, Key, Names, Strength, TableFact};
use crate::uses::{Effect, between, loops_around, mutations};

/// A test of whether a key of one name is unique, such as `df["k"].is_unique`.
struct KeyTest {
    name: Name,
    key: Names,
    true_when_unique: bool,
    library: Library,
}

impl Eval<'_> {
    /// `fact` of `name`, with what the checks between `since` and `until` add to it.
    pub(crate) fn after_guards(
        &self,
        fact: DomainFact,
        name: &Name,
        since: TextSize,
        until: TextSize,
        levels: &[Level<'_>],
    ) -> DomainFact {
        if !matches!(
            fact,
            DomainFact::Table(_) | DomainFact::Array(_) | DomainFact::Unknown
        ) {
            return fact;
        }
        let mut ndim = None;
        let mut keys = Vec::new();
        for statement in code::dominating(levels, since) {
            if let Some(test) = stopping_key_test(statement).filter(|test| test.name == *name)
                && !self.changed_for(&test, statement.end(), until, levels)
            {
                keys.push(Key {
                    columns: test.key,
                    library: test.library,
                    strength: Strength::AllKeys,
                });
            }
            if ndim.is_none()
                && let Some(test) = leaving_condition(statement)
            {
                ndim = self.guarded_ndim(test, name);
            }
        }
        match &fact {
            DomainFact::Table(table) if !keys.is_empty() => {
                let mut table = (**table).clone();
                table.keys.extend(keys);
                table.into()
            }
            DomainFact::Unknown if !keys.is_empty() => TableFact {
                keys,
                ..TableFact::unproven()
            }
            .into(),
            DomainFact::Array(array) => ArrayFact {
                ndim: array.ndim.or(ndim),
                ..*array
            }
            .into(),
            DomainFact::Unknown => ArrayFact {
                ndim,
                ..ArrayFact::default()
            }
            .into(),
            _ => fact,
        }
    }

    fn changed_for(
        &self,
        test: &KeyTest,
        since: TextSize,
        until: TextSize,
        levels: &[Level<'_>],
    ) -> bool {
        if test.library == Library::Polars {
            self.written(&test.name, since, until, levels)
        } else {
            self.changed(&test.name, since, until, levels)
        }
    }

    /// Whether code between `since` and `until` writes into the object of `name` by that name.
    pub(crate) fn written(
        &self,
        name: &Name,
        since: TextSize,
        until: TextSize,
        levels: &[Level<'_>],
    ) -> bool {
        let loops = loops_around(levels, since, until);
        let index = mutations(self.db, self.file);
        between(
            index.within(Self::owner(levels), name),
            since,
            until,
            &loops,
        )
        .any(|found| matches!(found.effect, Effect::Write(_)))
    }

    /// The `ndim` that `name` has when `test`, which leaves the code, is false.
    fn guarded_ndim(&self, test: &Expr, name: &str) -> Option<u8> {
        if let Expr::BoolOp(operation) = test
            && operation.op == ast::BoolOp::Or
        {
            return (operation.values.iter()).find_map(|part| self.guarded_ndim(part, name));
        }
        let (left, op, right) = comparison(test)?;
        let is_ndim = |expr: &Expr| {
            matches!(expr, Expr::Attribute(attribute)
                if attribute.attr.as_str() == "ndim" && code::is_name(&attribute.value, name))
        };
        if op != CmpOp::NotEq {
            return None;
        }
        let bound = if is_ndim(left) {
            right
        } else if is_ndim(right) {
            left
        } else {
            return None;
        };
        self.constant(bound).and_then(|own| u8::try_from(own).ok())
    }

    /// Whether checks before the place prove that `name` has an element at `index`.
    pub(crate) fn has_element(&self, name: &ast::ExprName, index: i64) -> bool {
        let required = if index < 0 {
            index.unsigned_abs()
        } else {
            index.unsigned_abs().saturating_add(1)
        };
        let since = self.bound_by(&self.sem.before(name));
        let levels = self.levels(name.start());
        code::dominating(&levels, since)
            .filter_map(leaving_condition)
            .any(|test| self.guards_length(test, &name.id, required))
    }

    /// Whether `name` has at least `required` elements when `test` is false.
    fn guards_length(&self, test: &Expr, name: &str, required: u64) -> bool {
        if let Expr::BoolOp(operation) = test
            && operation.op == ast::BoolOp::Or
        {
            return (operation.values.iter()).any(|part| self.guards_length(part, name, required));
        }
        let Some((left, op, right)) = comparison(test) else {
            return false;
        };
        let (bound, op) = if is_length(left, name) {
            (right, op)
        } else if is_length(right, name) {
            let mirrored = match op {
                CmpOp::Gt => CmpOp::Lt,
                CmpOp::GtE => CmpOp::LtE,
                _ => return false,
            };
            (left, mirrored)
        } else {
            return false;
        };
        let Some(bound) = self.constant(bound).and_then(|own| u64::try_from(own).ok()) else {
            return false;
        };
        match op {
            CmpOp::Lt => bound >= required,
            CmpOp::LtE => bound.saturating_add(1) >= required,
            _ => false,
        }
    }

    /// The integer that `expr` is, or that the only assignment of its name gives it.
    fn constant(&self, expr: &Expr) -> Option<i64> {
        let Expr::Name(name) = expr else {
            return code::integer(expr);
        };
        let reaching = self.sem.reaching(name);
        let [definition] = reaching.definitions.as_slice() else {
            return None;
        };
        match self.source(*definition) {
            Source::Assigned { value, .. } => code::integer(value),
            _ => None,
        }
    }
}

fn comparison(test: &Expr) -> Option<(&Expr, CmpOp, &Expr)> {
    let comparison = test.as_compare_expr()?;
    match (&*comparison.ops, &*comparison.operands) {
        ([op], [left, right]) => Some((left, *op, right)),
        _ => None,
    }
}

/// The test of an `if` whose body never goes on to the next statement.
fn leaving_condition(statement: &Stmt) -> Option<&Expr> {
    let Stmt::If(node) = statement else {
        return None;
    };
    code::always_leaves(&node.body).then_some(&*node.test)
}

/// Whether `expr` is the number of elements of `name` along its first dimension, or in all.
fn is_length(expr: &Expr, name: &str) -> bool {
    match expr {
        Expr::Attribute(attribute) => {
            attribute.attr.as_str() == "size" && code::is_name(&attribute.value, name)
        }
        Expr::Call(call) => {
            code::is_name(&call.func, "len")
                && code::positional(call, 0).is_some_and(|value| code::is_name(value, name))
        }
        Expr::Subscript(subscript) => {
            matches!(&*subscript.value, Expr::Attribute(attribute)
                if attribute.attr.as_str() == "shape" && code::is_name(&attribute.value, name))
                && code::integer(&subscript.slice) == Some(0)
        }
        _ => false,
    }
}

/// The key test that `statement` makes, when the program stops on a repeated key.
fn stopping_key_test(statement: &Stmt) -> Option<KeyTest> {
    match statement {
        Stmt::Assert(node) => key_test(&node.test).filter(|test| test.true_when_unique),
        Stmt::If(node) => {
            let raises = matches!(node.body.first(), Some(Stmt::Raise(_)));
            key_test(&node.test).filter(|test| raises && !test.true_when_unique)
        }
        _ => None,
    }
}

/// The name and the columns of `df["k"]` or `df[["k", "l"]]`.
fn selected_key(expr: &Expr) -> Option<(Name, Names)> {
    let subscript = expr.as_subscript_expr()?;
    let name = subscript.value.as_name_expr()?;
    Some((name.id.clone(), code::column_names(&subscript.slice)?))
}

fn key_test(test: &Expr) -> Option<KeyTest> {
    match test {
        Expr::UnaryOp(operation) if operation.op == ast::UnaryOp::Not => {
            let inner = key_test(&operation.operand)?;
            Some(KeyTest {
                true_when_unique: !inner.true_when_unique,
                ..inner
            })
        }
        Expr::Attribute(attribute) if attribute.attr.as_str() == "is_unique" => {
            let (name, key) = selected_key(&attribute.value)?;
            Some(KeyTest {
                name,
                key,
                true_when_unique: true,
                library: Library::Pandas,
            })
        }
        Expr::Call(_) => {
            let (mask, "any", _) = code::method_call(test)? else {
                return None;
            };
            let (receiver, method, call) = code::method_call(mask)?;
            let library = match method {
                "duplicated" => Library::Pandas,
                "is_duplicated" => Library::Polars,
                _ => return None,
            };
            let named = || {
                let columns =
                    code::keyword(call, "subset").or_else(|| code::positional(call, 0))?;
                let key = code::column_names(columns).filter(|_| !code::passes_splat(call))?;
                Some((receiver.as_name_expr()?.id.clone(), key))
            };
            let (name, key) = selected_key(receiver).or_else(named)?;
            Some(KeyTest {
                name,
                key,
                true_when_unique: false,
                library,
            })
        }
        Expr::Compare(_) => {
            let (left, CmpOp::Eq, right) = comparison(test)? else {
                return None;
            };
            distinct_count(left, right).or_else(|| distinct_count(right, left))
        }
        _ => None,
    }
}

/// The test `df["k"].n_unique() == df.height`, or with any other count of the rows.
fn distinct_count(counted: &Expr, rows: &Expr) -> Option<KeyTest> {
    let (receiver, method, _) = code::method_call(counted)?;
    let library = match method {
        "n_unique" => Library::Polars,
        "nunique" => Library::Pandas,
        _ => return None,
    };
    let (name, key) = selected_key(receiver)?;
    let counts_rows = match rows {
        Expr::Attribute(attribute) => {
            attribute.attr.as_str() == "height" && code::is_name(&attribute.value, &name)
        }
        rows => is_length(rows, &name),
    };
    counts_rows.then_some(KeyTest {
        name,
        key,
        true_when_unique: true,
        library,
    })
}
