//! Expressions.

use ruff_python_ast::token::{Token, TokenKind};
use ruff_python_ast::{self as ast, ArgOrKeyword, Expr};
use ruff_text_size::Ranged;

use super::{Builder, Open, is_trivia, start_of};
use crate::syntax_view::{SynField, SynKind};

/// A node that is open while the builder works on its first child.
pub(super) struct Spine<'s> {
    open: Open,
    outer: &'s Expr,
}

/// The kind of `outer` and its first child, when that child can nest without bound.
fn left_operand(outer: &Expr) -> Option<(SynKind, SynField, &Expr)> {
    Some(match outer {
        Expr::Attribute(outer) => (SynKind::Attribute, SynField::Object, &outer.value),
        Expr::Call(outer) => (SynKind::Call, SynField::Function, &outer.func),
        Expr::Subscript(outer) => (SynKind::Subscript, SynField::Value, &outer.value),
        Expr::BinOp(outer) => (SynKind::BinaryOperator, SynField::Left, &outer.left),
        _ => return None,
    })
}

/// Whether `e` nests another expression at its start, and the first token is a name.
fn starts_with_name(e: &Expr) -> bool {
    let mut first = e;
    while let Some((_, _, left)) = left_operand(first) {
        if start_of(left) != start_of(e) {
            return false;
        }
        first = left;
    }
    first.is_name_expr() && !e.is_name_expr()
}

/// Whether `e` reads as `Name[...]`, which the grammar takes for a generic type.
fn is_generic(e: &Expr) -> bool {
    e.as_subscript_expr()
        .is_some_and(|subscript| subscript.value.is_name_expr())
}

/// The operands of a `|` chain that starts with a generic. The grammar builds a `union_type` only
/// then.
fn union_operands(e: &Expr) -> Option<Vec<&Expr>> {
    let start = start_of(e);
    let mut operands = Vec::new();
    let mut left = e;
    while let Expr::BinOp(union) = left
        && union.op == ast::Operator::BitOr
        && start_of(left) == start
    {
        operands.push(&*union.right);
        left = &union.left;
    }
    if operands.is_empty() || start_of(left) != start || !is_generic(left) {
        return None;
    }
    operands.push(left);
    operands.reverse();
    Some(operands)
}

impl<'s> Builder<'s> {
    pub(super) fn value(&mut self, e: &'s Expr, field: SynField) {
        if let Expr::Tuple(t) = e
            && !t.parenthesized
        {
            let node = self.open(SynKind::ExpressionList, field);
            self.bare_tuple(&t.elts);
            self.close(node);
        } else {
            self.expression(e, field);
        }
    }

    /// The elements of a tuple without parentheses.
    pub(super) fn bare_tuple(&mut self, elements: &'s [Expr]) {
        for (index, element) in elements.iter().enumerate() {
            self.commas();
            if index == 0 {
                self.loose_element(element, SynField::None);
            } else {
                self.expression(element, SynField::None);
            }
        }
        self.commas();
    }

    /// An element where the grammar binds a star to the first name only, so that `*a.b` is an
    /// attribute of `*a`.
    fn loose_element(&mut self, e: &'s Expr, field: SynField) {
        match e {
            Expr::Starred(starred) if starts_with_name(&starred.value) => {
                self.expression(&starred.value, field);
            }
            _ => self.expression(e, field),
        }
    }

    pub(super) fn target(&mut self, e: &'s Expr, field: SynField) {
        if self.at_paren_before(start_of(e)) {
            let node = self.open(SynKind::TuplePattern, field);
            self.token();
            self.target(e, SynField::None);
            self.expect(TokenKind::Rpar);
            self.close(node);
            return;
        }
        match e {
            Expr::Tuple(t) => {
                let node = self.open(
                    if t.parenthesized {
                        SynKind::TuplePattern
                    } else {
                        SynKind::PatternList
                    },
                    field,
                );
                if t.parenthesized {
                    self.token();
                }
                for item in &t.elts {
                    self.commas();
                    self.target(item, SynField::None);
                }
                self.commas();
                if t.parenthesized {
                    self.expect(TokenKind::Rpar);
                }
                self.close(node);
            }
            Expr::List(t) => {
                let node = self.open(SynKind::ListPattern, field);
                self.token();
                for item in &t.elts {
                    self.commas();
                    self.target(item, SynField::None);
                }
                self.commas();
                self.expect(TokenKind::Rsqb);
                self.close(node);
            }
            Expr::Starred(s) => {
                let node = self.open(SynKind::ListSplatPattern, field);
                self.token();
                self.target(&s.value, SynField::None);
                self.close(node);
            }
            e => self.expression(e, field),
        }
    }

    pub(super) fn type_annotation(&mut self, e: &'s Expr, field: SynField) {
        let node = self.open(SynKind::Type, field);
        let bare = !self.at_paren_before(start_of(e));
        if bare && let Some(operands) = union_operands(e) {
            self.union(&operands);
            self.close(node);
            return;
        }
        match e {
            Expr::Subscript(s)
                if bare
                    && matches!(&*s.value, Expr::Name(_))
                    && self.peek_start() == start_of(s) =>
            {
                let group = self.open(SynKind::GenericType, SynField::None);
                self.identifier(SynField::None);
                let part = self.open(SynKind::TypeParameter, SynField::None);
                self.token();
                match &*s.slice {
                    Expr::Tuple(t) if !t.parenthesized => {
                        for item in &t.elts {
                            self.commas();
                            self.type_annotation(item, SynField::None);
                        }
                        self.commas();
                    }
                    item => self.type_annotation(item, SynField::None),
                }
                self.expect(TokenKind::Rsqb);
                self.close(part);
                self.close(group);
            }
            Expr::Starred(s) if matches!(&*s.value, Expr::Name(_)) => {
                let group = self.open(SynKind::SplatType, SynField::None);
                self.token();
                self.expression(&s.value, SynField::None);
                self.close(group);
            }
            e => self.expression(e, SynField::None),
        }
        self.close(node);
    }

    /// The grammar nests the generics at the start of a union to the left, and reads everything
    /// after them as one expression.
    fn union(&mut self, operands: &[&'s Expr]) {
        let generics = operands.iter().take_while(|e| is_generic(e)).count();
        let (generics, rest) = operands.split_at(generics);
        let unions = generics.len() - usize::from(rest.is_empty());
        let mut open = Vec::with_capacity(unions * 2);
        for depth in 0..unions {
            if depth > 0 {
                open.push(self.open(SynKind::Type, SynField::None));
            }
            open.push(self.open(SynKind::UnionType, SynField::None));
        }
        for (index, generic) in generics.iter().enumerate() {
            if index > 0 {
                self.token();
            }
            self.type_annotation(generic, SynField::None);
            if index > 0 {
                let closing = if open.len() > 1 { 2 } else { 1 };
                for node in open.split_off(open.len() - closing).into_iter().rev() {
                    self.close(node);
                }
            }
        }
        if let [first, others @ ..] = rest {
            self.token();
            let member = self.open(SynKind::Type, SynField::None);
            let mut operations = Vec::with_capacity(others.len());
            for depth in 0..others.len() {
                let field = if depth == 0 {
                    SynField::None
                } else {
                    SynField::Left
                };
                operations.push(self.open(SynKind::BinaryOperator, field));
            }
            let field = if others.is_empty() {
                SynField::None
            } else {
                SynField::Left
            };
            self.expression(first, field);
            for operand in others {
                self.token_in(SynField::Operator);
                self.expression(operand, SynField::Right);
                if let Some(operation) = operations.pop() {
                    self.close(operation);
                }
            }
            self.close(member);
        }
        while let Some(node) = open.pop() {
            self.close(node);
        }
    }

    pub(super) fn arguments(&mut self, a: &'s ast::Arguments, field: SynField, call: bool) {
        if call
            && a.keywords.is_empty()
            && let [Expr::Generator(group)] = &*a.args
            && !group.parenthesized
        {
            let node = self.open(SynKind::GeneratorExpression, field);
            self.token();
            self.expression(&group.elt, SynField::Body);
            self.comprehensions(&group.generators);
            self.commas();
            self.expect(TokenKind::Rpar);
            self.close(node);
            return;
        }
        let node = self.open(SynKind::ArgumentList, field);
        self.expect(TokenKind::Lpar);
        for item in a.iter_source_order() {
            self.commas();
            match item {
                ArgOrKeyword::Arg(e) => self.expression(e, SynField::None),
                ArgOrKeyword::Keyword(k) => {
                    if k.arg.is_some() {
                        let inner = self.open(SynKind::KeywordArgument, SynField::None);
                        self.identifier(SynField::Name);
                        self.token();
                        self.expression(&k.value, SynField::Value);
                        self.close(inner);
                    } else {
                        let inner = self.open(SynKind::DictionarySplat, SynField::None);
                        self.token();
                        self.expression(&k.value, SynField::None);
                        self.close(inner);
                    }
                }
            }
        }
        self.commas();
        self.expect(TokenKind::Rpar);
        self.close(node);
    }

    pub(super) fn comprehensions(&mut self, gs: &'s [ast::Comprehension]) {
        for group in gs {
            let node = self.open(SynKind::ForInClause, SynField::None);
            if group.is_async {
                self.token();
            }
            self.token();
            self.target(&group.target, SynField::Left);
            self.token();
            match &group.iter {
                Expr::Tuple(t) if !t.parenthesized => {
                    for item in &t.elts {
                        self.commas_in(SynField::Right);
                        self.expression(item, SynField::Right);
                    }
                    self.commas();
                }
                e => self.expression(e, SynField::Right),
            }
            self.close(node);
            for i in &group.ifs {
                let node = self.open(SynKind::IfClause, SynField::None);
                self.token();
                self.expression(i, SynField::None);
                self.close(node);
            }
        }
    }

    pub(super) fn number(&mut self, field: SynField) {
        let text = self.token_text();
        let hexadecimal = matches!(text, [b'0', b'x' | b'X', ..]);
        let float = !hexadecimal && text.iter().any(|byte| matches!(byte, b'.' | b'e' | b'E'));
        let kind = if float {
            SynKind::Float
        } else {
            SynKind::Integer
        };
        self.token_as(kind, field);
    }

    fn display(&mut self, kind: SynKind, elements: &'s [Expr], close: TokenKind, field: SynField) {
        let [element @ Expr::Starred(_)] = elements else {
            self.sequence(kind, elements, close, field);
            return;
        };
        let comma = self.tokens[self.next..]
            .iter()
            .skip_while(|token| start_of(*token) < element.end().to_u32())
            .map(Token::kind)
            .find(|kind| !is_trivia(*kind) && *kind != TokenKind::Rpar);
        if comma == Some(TokenKind::Comma) {
            self.sequence(kind, elements, close, field);
            return;
        }
        let node = self.open(kind, field);
        self.token();
        self.loose_element(element, SynField::None);
        self.expect(close);
        self.close(node);
    }

    fn sequence(&mut self, k: SynKind, elts: &'s [Expr], close: TokenKind, field: SynField) {
        let node = self.open(k, field);
        self.token();
        for item in elts {
            self.commas();
            self.expression(item, SynField::None);
        }
        self.commas();
        self.expect(close);
        self.close(node);
    }

    /// Adds one expression. Long chains such as `a + b + c` and `x.f().g()` nest to the left, so
    /// their depth lives in [`Builder::spine`] and not on the call stack.
    pub(super) fn expression(&mut self, e: &'s Expr, field: SynField) {
        if self.broken {
            if e.range().is_empty() {
                return;
            }
            if self.peek() != TokenKind::Lpar {
                self.recover_to(start_of(e));
            }
        }
        if self.at_paren_before(start_of(e)) {
            let node = self.open(SynKind::ParenthesizedExpression, field);
            self.token();
            self.expression(e, SynField::None);
            self.expect(TokenKind::Rpar);
            self.close(node);
            return;
        }
        let depth = self.spine.len();
        let (mut inner, mut inner_field) = (e, field);
        while let Some((kind, left_field, left)) = left_operand(inner) {
            let open = self.open(kind, inner_field);
            self.spine.push(Spine { open, outer: inner });
            let parenthesized = start_of(left) != start_of(inner);
            (inner, inner_field) = (left, left_field);
            if parenthesized {
                break;
            }
        }
        if self.spine.len() == depth {
            self.operand(e, field);
            return;
        }
        self.expression(inner, inner_field);
        while self.spine.len() > depth {
            let Some(Spine { open, outer }) = self.spine.pop() else {
                return;
            };
            self.after_left_operand(outer);
            self.close(open);
        }
    }

    /// The rest of a node whose first child is done.
    fn after_left_operand(&mut self, outer: &'s Expr) {
        match outer {
            Expr::Attribute(_) => {
                self.token();
                self.identifier(SynField::Attribute);
            }
            Expr::Call(call) => self.arguments(&call.arguments, SynField::Arguments, true),
            Expr::Subscript(subscript) => {
                self.token();
                match &*subscript.slice {
                    Expr::Tuple(tuple) if !tuple.parenthesized => {
                        for item in &tuple.elts {
                            self.commas();
                            self.loose_element(item, SynField::Subscript);
                        }
                        self.commas();
                    }
                    item => self.loose_element(item, SynField::Subscript),
                }
                self.expect(TokenKind::Rsqb);
            }
            Expr::BinOp(operation) => {
                self.token_in(SynField::Operator);
                self.expression(&operation.right, SynField::Right);
            }
            _ => {}
        }
    }

    /// An expression that does not start with another one, or that no operand can nest deeply in.
    fn operand(&mut self, e: &'s Expr, field: SynField) {
        match e {
            Expr::Name(_) if self.peek() == TokenKind::Star => {
                let node = self.open(SynKind::ListSplat, field);
                self.token();
                self.identifier(SynField::None);
                self.close(node);
            }
            Expr::Name(_) => self.identifier(field),
            Expr::Attribute(_) | Expr::Call(_) | Expr::Subscript(_) | Expr::BinOp(_) => {}
            Expr::Slice(s) => {
                let node = self.open(SynKind::Slice, field);
                if let Some(item) = &s.lower {
                    self.expression(item, SynField::None);
                }
                self.expect(TokenKind::Colon);
                if let Some(item) = &s.upper {
                    self.expression(item, SynField::None);
                }
                self.expect(TokenKind::Colon);
                if let Some(item) = &s.step {
                    self.expression(item, SynField::None);
                }
                self.close(node);
            }
            Expr::BoolOp(b) => {
                let n = b.values.len().saturating_sub(1);
                let mut os = Vec::with_capacity(n);
                for i in 0..n {
                    os.push(self.open(
                        SynKind::BooleanOperator,
                        if i == 0 { field } else { SynField::Left },
                    ));
                }
                self.expression(&b.values[0], SynField::Left);
                for v in &b.values[1..] {
                    self.token_in(SynField::Operator);
                    self.expression(v, SynField::Right);
                    if let Some(node) = os.pop() {
                        self.close(node);
                    }
                }
            }
            Expr::UnaryOp(u) => {
                let not = matches!(u.op, ast::UnaryOp::Not);
                let node = self.open(
                    if not {
                        SynKind::NotOperator
                    } else {
                        SynKind::UnaryOperator
                    },
                    field,
                );
                self.token_in(if not {
                    SynField::None
                } else {
                    SynField::Operator
                });
                self.expression(&u.operand, SynField::Argument);
                self.close(node);
            }
            Expr::Compare(c) => {
                let node = self.open(SynKind::ComparisonOperator, field);
                self.expression(&c.operands[0], SynField::None);
                for (op, item) in c.ops.iter().zip(&c.operands[1..]) {
                    match op {
                        ast::CmpOp::NotIn | ast::CmpOp::IsNot => {
                            let inner = self.open(
                                if matches!(op, ast::CmpOp::NotIn) {
                                    SynKind::TokenNotIn
                                } else {
                                    SynKind::TokenIsNot
                                },
                                SynField::Operators,
                            );
                            self.token();
                            self.token();
                            self.close(inner);
                        }
                        _ => self.token_in(SynField::Operators),
                    }
                    self.expression(item, SynField::None);
                }
                self.close(node);
            }
            Expr::NumberLiteral(_) => self.number(field),
            Expr::BooleanLiteral(b) => self.token_as(
                if b.value {
                    SynKind::True
                } else {
                    SynKind::False
                },
                field,
            ),
            Expr::NoneLiteral(_) => self.token_as(SynKind::NoneLiteral, field),
            Expr::EllipsisLiteral(_) => self.token_as(SynKind::Ellipsis, field),
            Expr::StringLiteral(literal) => {
                self.strings(literal.value.iter(), field, |builder, _, field| {
                    builder.string(field);
                });
            }
            Expr::BytesLiteral(literal) => {
                self.strings(literal.value.iter(), field, |builder, _, field| {
                    builder.string(field);
                });
            }
            Expr::FString(literal) => {
                self.strings(
                    literal.value.iter(),
                    field,
                    |builder, part, field| match part {
                        ast::FStringPartRef::Literal(_) => builder.string(field),
                        ast::FStringPartRef::FString(part) => {
                            builder.interpolated_string(&part.elements, field);
                        }
                    },
                );
            }
            Expr::TString(literal) => {
                self.strings(literal.value.iter(), field, |builder, part, field| {
                    builder.interpolated_string(&part.elements, field);
                });
            }
            Expr::List(list) => {
                self.display(SynKind::List, &list.elts, TokenKind::Rsqb, field);
            }
            Expr::Set(set) => self.display(SynKind::Set, &set.elts, TokenKind::Rbrace, field),
            Expr::Tuple(t) if t.parenthesized => {
                self.sequence(SynKind::Tuple, &t.elts, TokenKind::Rpar, field);
            }
            Expr::Tuple(_) => self.value(e, field),
            Expr::Dict(d) => {
                let node = self.open(SynKind::Dictionary, field);
                self.token();
                for it in d {
                    self.commas();
                    if let Some(k) = &it.key {
                        let inner = self.open(SynKind::Pair, SynField::None);
                        self.expression(k, SynField::Key);
                        self.token();
                        self.expression(&it.value, SynField::Value);
                        self.close(inner);
                    } else {
                        let inner = self.open(SynKind::DictionarySplat, SynField::None);
                        self.token();
                        self.expression(&it.value, SynField::None);
                        self.close(inner);
                    }
                }
                self.commas();
                self.expect(TokenKind::Rbrace);
                self.close(node);
            }
            Expr::ListComp(c) => {
                let node = self.open(SynKind::ListComprehension, field);
                self.token();
                self.expression(&c.elt, SynField::Body);
                self.comprehensions(&c.generators);
                self.expect(TokenKind::Rsqb);
                self.close(node);
            }
            Expr::SetComp(c) => {
                let node = self.open(SynKind::SetComprehension, field);
                self.token();
                self.expression(&c.elt, SynField::Body);
                self.comprehensions(&c.generators);
                self.expect(TokenKind::Rbrace);
                self.close(node);
            }
            Expr::Generator(c) => {
                let node = self.open(SynKind::GeneratorExpression, field);
                self.expect(TokenKind::Lpar);
                self.expression(&c.elt, SynField::Body);
                self.comprehensions(&c.generators);
                self.expect(TokenKind::Rpar);
                self.close(node);
            }
            Expr::DictComp(c) => {
                let node = self.open(SynKind::DictionaryComprehension, field);
                self.token();
                let inner = self.open(SynKind::Pair, SynField::Body);
                if let Some(k) = &c.key {
                    self.expression(k, SynField::Key);
                }
                self.token();
                self.expression(&c.value, SynField::Value);
                self.close(inner);
                self.comprehensions(&c.generators);
                self.expect(TokenKind::Rbrace);
                self.close(node);
            }
            Expr::Lambda(l) => {
                let node = self.open(SynKind::Lambda, field);
                self.token();
                if let Some(part) = &l.parameters {
                    let inner = self.open(SynKind::LambdaParameters, SynField::Parameters);
                    self.parameters(part);
                    self.close(inner);
                }
                self.token();
                self.expression(&l.body, SynField::Body);
                self.close(node);
            }
            Expr::If(i) => {
                let node = self.open(SynKind::ConditionalExpression, field);
                self.expression(&i.body, SynField::None);
                self.token();
                self.expression(&i.test, SynField::None);
                self.token();
                self.expression(&i.orelse, SynField::None);
                self.close(node);
            }
            Expr::Named(n) => {
                let node = self.open(SynKind::NamedExpression, field);
                self.expression(&n.target, SynField::Name);
                self.token();
                self.expression(&n.value, SynField::Value);
                self.close(node);
            }
            Expr::Starred(s) => {
                let node = self.open(SynKind::ListSplat, field);
                self.token();
                self.expression(&s.value, SynField::None);
                self.close(node);
            }
            Expr::Await(a) => {
                let node = self.open(SynKind::Await, field);
                self.token();
                self.expression(&a.value, SynField::None);
                self.close(node);
            }
            Expr::Yield(y) => {
                let node = self.open(SynKind::Yield, field);
                self.token();
                if let Some(v) = &y.value {
                    self.value(v, SynField::None);
                }
                self.close(node);
            }
            Expr::YieldFrom(y) => {
                let node = self.open(SynKind::Yield, field);
                self.token();
                self.token();
                self.expression(&y.value, SynField::None);
                self.close(node);
            }
            Expr::IpyEscapeCommand(_) => self.token(),
        }
    }
}
