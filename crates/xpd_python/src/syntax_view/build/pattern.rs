//! The patterns of `match` statements.

use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{self as ast, Expr, Pattern};

use super::{Builder, end_of, start_of};
use crate::syntax_view::{SynField, SynKind};

impl<'s> Builder<'s> {
    pub(super) fn case_pattern(&mut self, p: &'s Pattern, field: SynField) {
        let node = self.open(SynKind::CasePattern, field);
        self.pattern(p, SynField::None);
        self.close(node);
    }

    pub(super) fn pattern(&mut self, p: &'s Pattern, field: SynField) {
        if self.peek() != TokenKind::Lpar {
            self.recover_to(start_of(p));
        }
        if self.at_paren_before(start_of(p)) {
            let node = self.open(SynKind::TuplePattern, field);
            self.token();
            self.case_pattern(p, SynField::None);
            self.expect(TokenKind::Rpar);
            self.close(node);
            return;
        }
        match p {
            Pattern::MatchValue(v) => match &*v.value {
                Expr::UnaryOp(u) => {
                    self.token();
                    self.expression(&u.operand, field);
                }
                Expr::BinOp(_) => {
                    let node = self.open(SynKind::ComplexPattern, field);
                    while self.peek_start() < end_of(p) {
                        match self.peek() {
                            TokenKind::Int => self.token_as(SynKind::Integer, SynField::None),
                            TokenKind::Float | TokenKind::Complex => {
                                self.token_as(SynKind::Float, SynField::None);
                            }
                            _ => self.token(),
                        }
                    }
                    self.close(node);
                }
                Expr::Attribute(_) => self.dotted_name(end_of(p), field),
                e => self.expression(e, field),
            },
            Pattern::MatchSingleton(_) => {
                let k = match self.peek() {
                    TokenKind::True => SynKind::True,
                    TokenKind::False => SynKind::False,
                    _ => SynKind::NoneLiteral,
                };
                self.token_as(k, field);
            }
            Pattern::MatchSequence(s) => {
                let list = self.peek() == TokenKind::Lsqb;
                let node = self.open(
                    if list {
                        SynKind::ListPattern
                    } else {
                        SynKind::TuplePattern
                    },
                    field,
                );
                self.token();
                for item in &s.patterns {
                    self.commas();
                    self.case_pattern(item, SynField::None);
                }
                self.commas();
                self.expect(if list {
                    TokenKind::Rsqb
                } else {
                    TokenKind::Rpar
                });
                self.close(node);
            }
            Pattern::MatchMapping(m) => {
                let node = self.open(SynKind::DictPattern, field);
                self.token();
                for it in &m.items {
                    self.commas();
                    match it {
                        ast::MappingPatternItem::KeyPatternPair { key, pattern } => {
                            if let Expr::Attribute(_) = key {
                                self.dotted_name(end_of(key), SynField::Key);
                            } else {
                                self.expression(key, SynField::Key);
                            }
                            self.token();
                            self.case_pattern(pattern, SynField::Value);
                        }
                        ast::MappingPatternItem::Rest(_) => {
                            let inner = self.open(SynKind::SplatPattern, SynField::None);
                            self.token();
                            self.identifier(SynField::None);
                            self.close(inner);
                        }
                    }
                }
                self.commas();
                self.expect(TokenKind::Rbrace);
                self.close(node);
            }
            Pattern::MatchClass(c) => {
                let node = self.open(SynKind::ClassPattern, field);
                self.dotted_name(end_of(&*c.cls), SynField::None);
                self.token();
                for it in &c.arguments.items {
                    self.commas();
                    match it {
                        ast::PatternOrKeyword::Pattern(item) => {
                            self.case_pattern(item, SynField::None);
                        }
                        ast::PatternOrKeyword::Keyword(k) => {
                            let inner = self.open(SynKind::CasePattern, SynField::None);
                            let r = self.open(SynKind::KeywordPattern, SynField::None);
                            self.identifier(SynField::None);
                            self.token();
                            self.pattern(&k.pattern, SynField::None);
                            self.close(r);
                            self.close(inner);
                        }
                    }
                }
                self.commas();
                self.expect(TokenKind::Rpar);
                self.close(node);
            }
            Pattern::MatchStar(s) => {
                let node = self.open(SynKind::SplatPattern, field);
                self.token();
                if s.name.is_some() {
                    self.identifier(SynField::None);
                } else {
                    self.token_as(SynKind::TokenUnderscore, SynField::None);
                }
                self.close(node);
            }
            Pattern::MatchAs(a) => match (&a.pattern, &a.name) {
                (Some(item), _) => {
                    let node = self.open(SynKind::AsPattern, field);
                    self.case_pattern(item, SynField::None);
                    self.token();
                    self.identifier(SynField::None);
                    self.close(node);
                }
                (None, Some(n)) => self.dotted_name(end_of(n), field),
                (None, None) => self.token_as(SynKind::TokenUnderscore, field),
            },
            Pattern::MatchOr(u) => {
                let node = self.open(SynKind::UnionPattern, field);
                for item in &u.patterns {
                    self.expect(TokenKind::Vbar);
                    self.pattern(item, SynField::None);
                }
                self.close(node);
            }
        }
    }
}
