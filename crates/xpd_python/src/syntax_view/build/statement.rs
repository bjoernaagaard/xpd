//! Statements.

use ruff_python_ast::token::{Token, TokenKind};
use ruff_python_ast::{self as ast, Expr, Pattern, Stmt, TypeParam};

use super::{Builder, Open, end_of, is_trivia, start_of};
use crate::syntax_view::{SynField, SynKind};

impl<'s> Builder<'s> {
    pub(super) fn block(&mut self, body: &'s [Stmt], field: SynField) {
        let Some(first) = body.first() else { return };
        let indent = self.indentation(start_of(first));
        let node = self.open(SynKind::Block, field);
        for s in body {
            self.statement(s);
        }
        self.trailing_comments(indent);
        self.close(node);
    }

    pub(super) fn statement(&mut self, s: &'s Stmt) {
        self.recover_to(start_of(s));
        self.statement_inner(s);
        self.recover_to(end_of(s));
        while self.peek() == TokenKind::Semi {
            self.token();
        }
    }

    fn statement_inner(&mut self, s: &'s Stmt) {
        match s {
            Stmt::Expr(e) => {
                let node = self.open(SynKind::ExpressionStatement, SynField::None);
                match &*e.value {
                    Expr::Tuple(t) if !t.parenthesized => self.bare_tuple(&t.elts),
                    item => self.expression(item, SynField::None),
                }
                self.close(node);
            }
            Stmt::Assign(a) => {
                let node = self.open(SynKind::ExpressionStatement, SynField::None);
                self.assignment(&a.targets, &a.value);
                self.close(node);
            }
            Stmt::AugAssign(a) => {
                let node = self.open(SynKind::ExpressionStatement, SynField::None);
                let inner = self.open(SynKind::AugmentedAssignment, SynField::None);
                self.target(&a.target, SynField::Left);
                self.token_in(SynField::Operator);
                self.value(&a.value, SynField::Right);
                self.close(inner);
                self.close(node);
            }
            Stmt::AnnAssign(a) => {
                let node = self.open(SynKind::ExpressionStatement, SynField::None);
                let inner = self.open(SynKind::Assignment, SynField::None);
                self.target(&a.target, SynField::Left);
                self.token();
                self.type_annotation(&a.annotation, SynField::Type);
                if let Some(v) = &a.value {
                    self.token();
                    self.value(v, SynField::Right);
                }
                self.close(inner);
                self.close(node);
            }
            Stmt::Return(r) => {
                let node = self.open(SynKind::ReturnStatement, SynField::None);
                self.token();
                if let Some(v) = &r.value {
                    self.value(v, SynField::None);
                }
                self.close(node);
            }
            Stmt::Delete(definition) => {
                let node = self.open(SynKind::DeleteStatement, SynField::None);
                self.token();
                let multi = definition.targets.len() > 1;
                let inner = multi.then(|| self.open(SynKind::ExpressionList, SynField::None));
                for t in &definition.targets {
                    self.commas();
                    self.expression(t, SynField::None);
                }
                if let Some(inner) = inner {
                    self.commas();
                    self.close(inner);
                }
                self.close(node);
            }
            Stmt::Raise(r) => {
                let node = self.open(SynKind::RaiseStatement, SynField::None);
                self.token();
                if let Some(e) = &r.exc {
                    self.value(e, SynField::None);
                }
                if let Some(clause) = &r.cause {
                    self.token();
                    self.expression(clause, SynField::Cause);
                }
                self.close(node);
            }
            Stmt::Assert(a) => {
                let node = self.open(SynKind::AssertStatement, SynField::None);
                self.token();
                self.expression(&a.test, SynField::None);
                if let Some(m) = &a.msg {
                    self.commas();
                    self.expression(m, SynField::None);
                }
                self.close(node);
            }
            Stmt::Pass(_) => self.keyword_node(SynKind::PassStatement),
            Stmt::Break(_) => self.keyword_node(SynKind::BreakStatement),
            Stmt::Continue(_) => self.keyword_node(SynKind::ContinueStatement),
            Stmt::Global(group) => {
                let node = self.open(SynKind::GlobalStatement, SynField::None);
                self.token();
                for _ in &group.names {
                    self.commas();
                    self.identifier(SynField::None);
                }
                self.close(node);
            }
            Stmt::Nonlocal(group) => {
                let node = self.open(SynKind::NonlocalStatement, SynField::None);
                self.token();
                for _ in &group.names {
                    self.commas();
                    self.identifier(SynField::None);
                }
                self.close(node);
            }
            Stmt::Import(m) => {
                let node = self.open(SynKind::ImportStatement, SynField::None);
                self.expect(TokenKind::Lazy);
                self.token();
                self.aliases(&m.names);
                self.close(node);
            }
            Stmt::ImportFrom(m) => self.import_from(m),
            Stmt::TypeAlias(t) => {
                let node = self.open(SynKind::TypeAliasStatement, SynField::None);
                self.token();
                let inner = self.open(SynKind::Type, SynField::Left);
                if let Some(tp) = &t.type_params {
                    let group = self.open(SynKind::GenericType, SynField::None);
                    self.identifier(SynField::None);
                    self.type_params(tp, SynField::None);
                    self.close(group);
                } else {
                    self.expression(&t.name, SynField::None);
                }
                self.close(inner);
                self.token();
                self.type_annotation(&t.value, SynField::Right);
                self.close(node);
            }
            Stmt::If(i) => {
                let node = self.open(SynKind::IfStatement, SynField::None);
                self.token();
                self.expression(&i.test, SynField::Condition);
                self.expect(TokenKind::Colon);
                self.block(&i.body, SynField::Consequence);
                for clause in &i.elif_else_clauses {
                    if let Some(t) = &clause.test {
                        let inner = self.open(SynKind::ElifClause, SynField::Alternative);
                        self.token();
                        self.expression(t, SynField::Condition);
                        self.expect(TokenKind::Colon);
                        self.block(&clause.body, SynField::Consequence);
                        self.close(inner);
                    } else {
                        self.else_clause(&clause.body, SynField::Alternative);
                    }
                }
                self.close(node);
            }
            Stmt::For(each) => {
                let node = self.open(SynKind::ForStatement, SynField::None);
                if each.is_async {
                    self.token();
                }
                self.token();
                self.target(&each.target, SynField::Left);
                self.token();
                self.value(&each.iter, SynField::Right);
                self.expect(TokenKind::Colon);
                self.block(&each.body, SynField::Body);
                self.else_clause(&each.orelse, SynField::Alternative);
                self.close(node);
            }
            Stmt::While(w) => {
                let node = self.open(SynKind::WhileStatement, SynField::None);
                self.token();
                self.expression(&w.test, SynField::Condition);
                self.expect(TokenKind::Colon);
                self.block(&w.body, SynField::Body);
                self.else_clause(&w.orelse, SynField::Alternative);
                self.close(node);
            }
            Stmt::Try(t) => {
                let node = self.open(SynKind::TryStatement, SynField::None);
                self.token();
                self.expect(TokenKind::Colon);
                self.block(&t.body, SynField::Body);
                for handler in &t.handlers {
                    let ast::ExceptHandler::ExceptHandler(handler) = handler;
                    let inner = self.open(SynKind::ExceptClause, SynField::None);
                    self.token();
                    self.expect(TokenKind::Star);
                    if let Some(ty) = &handler.type_ {
                        match &**ty {
                            Expr::Tuple(tu) if !tu.parenthesized => {
                                for item in &tu.elts {
                                    self.commas();
                                    self.expression(item, SynField::Value);
                                }
                            }
                            _ if handler.name.is_some() => {
                                let part = self.open(SynKind::AsPattern, SynField::Value);
                                self.expression(ty, SynField::None);
                                self.token();
                                let group = self.open(SynKind::AsPatternTarget, SynField::Alias);
                                self.identifier(SynField::None);
                                self.close(group);
                                self.close(part);
                            }
                            ty => self.expression(ty, SynField::Value),
                        }
                    }
                    self.expect(TokenKind::Colon);
                    self.block(&handler.body, SynField::None);
                    self.close(inner);
                }
                self.else_clause(&t.orelse, SynField::None);
                if !t.finalbody.is_empty() {
                    let inner = self.open(SynKind::FinallyClause, SynField::None);
                    self.token();
                    self.expect(TokenKind::Colon);
                    self.block(&t.finalbody, SynField::None);
                    self.close(inner);
                }
                self.close(node);
            }
            Stmt::With(w) => {
                let node = self.open(SynKind::WithStatement, SynField::None);
                if w.is_async {
                    self.token();
                }
                self.token();
                let clause = self.open(SynKind::WithClause, SynField::None);
                let paren = w
                    .items
                    .first()
                    .is_some_and(|item| self.at_paren_before(start_of(item)));
                if paren {
                    self.token();
                }
                for it in &w.items {
                    self.commas();
                    let inner = self.open(SynKind::WithItem, SynField::None);
                    if let Some(v) = &it.optional_vars {
                        let part = self.open(SynKind::AsPattern, SynField::Value);
                        self.expression(&it.context_expr, SynField::None);
                        self.token();
                        let group = self.open(SynKind::AsPatternTarget, SynField::Alias);
                        self.expression(v, SynField::None);
                        self.close(group);
                        self.close(part);
                    } else {
                        self.expression(&it.context_expr, SynField::Value);
                    }
                    self.close(inner);
                }
                self.commas();
                if paren {
                    self.expect(TokenKind::Rpar);
                }
                self.close(clause);
                self.expect(TokenKind::Colon);
                self.block(&w.body, SynField::Body);
                self.close(node);
            }
            Stmt::FunctionDef(definition) => {
                let node = self.decorators(&definition.decorator_list);
                let inner = self.open(
                    SynKind::FunctionDefinition,
                    if node.is_some() {
                        SynField::Definition
                    } else {
                        SynField::None
                    },
                );
                if definition.is_async {
                    self.token();
                }
                self.token();
                self.identifier(SynField::Name);
                if let Some(t) = &definition.type_params {
                    self.type_params(t, SynField::TypeParameters);
                }
                let part = self.open(SynKind::Parameters, SynField::Parameters);
                self.expect(TokenKind::Lpar);
                self.parameters(&definition.parameters);
                self.expect(TokenKind::Rpar);
                self.close(part);
                if let Some(r) = &definition.returns {
                    self.token();
                    self.type_annotation(r, SynField::ReturnType);
                }
                self.expect(TokenKind::Colon);
                self.block(&definition.body, SynField::Body);
                self.close(inner);
                if let Some(node) = node {
                    self.close(node);
                }
            }
            Stmt::ClassDef(definition) => {
                let node = self.decorators(&definition.decorator_list);
                let inner = self.open(
                    SynKind::ClassDefinition,
                    if node.is_some() {
                        SynField::Definition
                    } else {
                        SynField::None
                    },
                );
                self.token();
                self.identifier(SynField::Name);
                if let Some(t) = &definition.type_params {
                    self.type_params(t, SynField::TypeParameters);
                }
                if let Some(a) = &definition.arguments {
                    self.arguments(a, SynField::Superclasses, false);
                }
                self.expect(TokenKind::Colon);
                self.block(&definition.body, SynField::Body);
                self.close(inner);
                if let Some(node) = node {
                    self.close(node);
                }
            }
            Stmt::Match(m) => {
                let node = self.open(SynKind::MatchStatement, SynField::None);
                self.token();
                match &*m.subject {
                    Expr::Tuple(t) if !t.parenthesized => {
                        for item in &t.elts {
                            self.commas();
                            self.expression(item, SynField::Subject);
                        }
                        self.commas();
                    }
                    item => self.expression(item, SynField::Subject),
                }
                self.expect(TokenKind::Colon);
                let indent = m
                    .cases
                    .first()
                    .and_then(|clause| self.indentation(start_of(clause)));
                self.trailing_comments(None);
                let b = self.enter(SynKind::Block, SynField::Body, self.end);
                for clause in &m.cases {
                    let inner = self.open(SynKind::CaseClause, SynField::Alternative);
                    self.token();
                    match &clause.pattern {
                        Pattern::MatchSequence(s)
                            if !matches!(self.peek(), TokenKind::Lpar | TokenKind::Lsqb)
                                || self.peek_start() != start_of(s)
                                || s.patterns
                                    .first()
                                    .is_some_and(|part| start_of(part) == start_of(s)) =>
                        {
                            for part in &s.patterns {
                                self.commas();
                                self.case_pattern(part, SynField::None);
                            }
                            self.commas();
                        }
                        part => self.case_pattern(part, SynField::None),
                    }
                    if let Some(group) = &clause.guard {
                        let handler = self.open(SynKind::IfClause, SynField::Guard);
                        self.token();
                        self.expression(group, SynField::None);
                        self.close(handler);
                    }
                    self.expect(TokenKind::Colon);
                    self.block(&clause.body, SynField::Consequence);
                    self.close(inner);
                }
                self.trailing_comments(indent);
                self.close(b);
                self.close(node);
            }
            Stmt::IpyEscapeCommand(_) => self.keyword_node(SynKind::ExpressionStatement),
        }
    }

    fn keyword_node(&mut self, k: SynKind) {
        let node = self.open(k, SynField::None);
        self.token();
        self.close(node);
    }

    fn else_clause(&mut self, body: &'s [Stmt], field: SynField) {
        if body.is_empty() {
            return;
        }
        let inner = self.open(SynKind::ElseClause, field);
        self.token();
        self.expect(TokenKind::Colon);
        self.block(body, SynField::Body);
        self.close(inner);
    }

    fn decorators(&mut self, decorators: &'s [ast::Decorator]) -> Option<Open> {
        if decorators.is_empty() {
            return None;
        }
        let node = self.open(SynKind::DecoratedDefinition, SynField::None);
        for definition in decorators {
            let inner = self.open(SynKind::Decorator, SynField::None);
            self.token();
            self.expression(&definition.expression, SynField::None);
            self.trailing_comments(None);
            self.close(inner);
        }
        Some(node)
    }

    pub(super) fn dotted_name(&mut self, end: u32, field: SynField) {
        let node = self.open(SynKind::DottedName, field);
        while self.peek_start() < end {
            if self.peek() == TokenKind::Dot {
                self.token();
            } else {
                self.identifier(SynField::None);
            }
        }
        self.close(node);
    }

    fn aliases(&mut self, names: &[ast::Alias]) {
        for a in names {
            self.commas();
            if a.asname.is_some() {
                let node = self.open(SynKind::AliasedImport, SynField::Name);
                self.dotted_name(end_of(&a.name), SynField::Name);
                self.token();
                self.identifier(SynField::Alias);
                self.close(node);
            } else {
                self.dotted_name(end_of(&a.name), SynField::Name);
            }
        }
        self.commas();
    }

    fn import_from(&mut self, m: &ast::StmtImportFrom) {
        let future = m.level == 0
            && m.module
                .as_ref()
                .is_some_and(|m| m.as_str() == "__future__");
        let node = self.open(
            if future {
                SynKind::FutureImportStatement
            } else {
                SynKind::ImportFromStatement
            },
            SynField::None,
        );
        self.expect(TokenKind::Lazy);
        self.token();
        if future {
            self.token_as(SynKind::TokenFuture, SynField::None);
        } else if m.level > 0 {
            let r = self.open(SynKind::RelativeImport, SynField::ModuleName);
            let part = self.open(SynKind::ImportPrefix, SynField::None);
            while matches!(self.peek(), TokenKind::Dot | TokenKind::Ellipsis) {
                self.flush();
                let start = self.peek_start();
                let dots = if self.peek() == TokenKind::Dot { 1 } else { 3 };
                for at in start..start + dots {
                    self.leaf(SynKind::TokenDot, SynField::None, at, at + 1);
                }
                self.advance();
            }
            self.close(part);
            if let Some(n) = &m.module {
                self.dotted_name(end_of(n), SynField::None);
            }
            self.close(r);
        } else if let Some(n) = &m.module {
            self.dotted_name(end_of(n), SynField::ModuleName);
        }
        self.token();
        let paren = self.peek() == TokenKind::Lpar;
        if paren {
            self.token();
        }
        if self.peek() == TokenKind::Star {
            self.keyword_node(SynKind::WildcardImport);
        } else {
            self.aliases(&m.names);
        }
        if paren {
            self.expect(TokenKind::Rpar);
        }
        self.close(node);
    }

    /// Each further target nests one assignment deeper on the right.
    fn assignment(&mut self, targets: &'s [Expr], value: &'s Expr) {
        let mut nodes = Vec::with_capacity(targets.len());
        for target in targets {
            let field = if nodes.is_empty() {
                SynField::None
            } else {
                SynField::Right
            };
            nodes.push(self.open(SynKind::Assignment, field));
            self.target(target, SynField::Left);
            self.token();
        }
        self.value(value, SynField::Right);
        while let Some(node) = nodes.pop() {
            self.close(node);
        }
    }

    pub(super) fn type_params(&mut self, t: &'s ast::TypeParams, field: SynField) {
        let part = self.open(SynKind::TypeParameter, field);
        self.token();
        for item in &t.type_params {
            self.commas();
            let node = self.open(SynKind::Type, SynField::None);
            if let TypeParam::TypeVar(v) = item {
                if let Some(b) = &v.bound {
                    let clause = self.open(SynKind::ConstrainedType, SynField::None);
                    let inner = self.open(SynKind::Type, SynField::None);
                    self.identifier(SynField::None);
                    self.close(inner);
                    self.token();
                    self.type_annotation(b, SynField::None);
                    self.close(clause);
                } else {
                    self.identifier(SynField::None);
                }
            } else {
                let group = self.open(SynKind::SplatType, SynField::None);
                self.token();
                self.identifier(SynField::None);
                self.close(group);
            }
            if let Some(default) = item.default() {
                self.token();
                self.type_annotation(default, SynField::None);
            }
            self.close(node);
        }
        self.commas();
        self.expect(TokenKind::Rsqb);
        self.close(part);
    }

    pub(super) fn parameters(&mut self, ps: &'s ast::Parameters) {
        for part in ps.iter_source_order() {
            self.separators();
            let (ann, def) = (part.annotation(), part.default());
            match (ann, def) {
                (None, None) => self.parameter_name(SynField::None),
                (Some(a), None) => {
                    let node = self.open(SynKind::TypedParameter, SynField::None);
                    self.parameter_name(SynField::None);
                    self.token();
                    self.type_annotation(a, SynField::Type);
                    self.close(node);
                }
                (None, Some(definition)) => {
                    let node = self.open(SynKind::DefaultParameter, SynField::None);
                    self.parameter_name(SynField::Name);
                    self.token();
                    self.expression(definition, SynField::Value);
                    self.close(node);
                }
                (Some(a), Some(definition)) => {
                    let node = self.open(SynKind::TypedDefaultParameter, SynField::None);
                    self.parameter_name(SynField::Name);
                    self.token();
                    self.type_annotation(a, SynField::Type);
                    self.token();
                    self.expression(definition, SynField::Value);
                    self.close(node);
                }
            }
        }
        self.separators();
    }

    /// Commas and the lone `/` and `*` separators before the next parameter.
    fn separators(&mut self) {
        loop {
            match self.peek() {
                TokenKind::Comma => self.token(),
                TokenKind::Slash => self.keyword_node(SynKind::PositionalSeparator),
                TokenKind::Star => {
                    let after = self.tokens[self.next + 1..]
                        .iter()
                        .map(Token::kind)
                        .find(|kind| !is_trivia(*kind));
                    if after == Some(TokenKind::Comma) {
                        self.keyword_node(SynKind::KeywordSeparator);
                    } else {
                        return;
                    }
                }
                _ => return,
            }
        }
    }

    fn parameter_name(&mut self, field: SynField) {
        let k = match self.peek() {
            TokenKind::Star => SynKind::ListSplatPattern,
            TokenKind::DoubleStar => SynKind::DictionarySplatPattern,
            _ => return self.identifier(field),
        };
        let node = self.open(k, field);
        self.token();
        self.identifier(SynField::None);
        self.close(node);
    }
}
