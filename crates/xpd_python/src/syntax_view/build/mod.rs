//! Builds a [`SyntaxView`] from the syntax tree and the tokens of Ruff.
//!
//! The builder walks the syntax tree and takes tokens in source order, so every node gets a range
//! that lies in its parent and after its previous sibling. That also holds after a syntax error,
//! where the tree and the tokens can disagree: each statement and expression first drops the
//! tokens that end up behind it.

mod expression;
mod pattern;
mod statement;
mod string;
mod token;

use ruff_python_ast::token::{Token, TokenKind};
use ruff_python_ast::{ModModule, PySourceType};
use ruff_python_parser::{Parsed, parse_unchecked_source};
use ruff_text_size::Ranged;

use super::{EXTRA, HAS_NAMED, NAMED, NO_NODE, SynField, SynKind, SyntaxNode, SyntaxView, offset};
use expression::Spine;
use token::token_kind;

pub(super) fn build(source: &str) -> SyntaxView {
    build_from(
        source,
        &parse_unchecked_source(source, PySourceType::Python),
    )
}

pub(super) fn build_from(source: &str, parsed: &Parsed<ModModule>) -> SyntaxView {
    let tokens: &[Token] = parsed.tokens();
    let end = offset(source.len());
    let mut nodes = Vec::with_capacity(tokens.len() * 2 + 8);
    nodes.push(SyntaxNode {
        kind: SynKind::Module,
        field: SynField::None,
        flags: NAMED,
        start: 0,
        end,
        parent: NO_NODE,
        after: 0,
        previous: NO_NODE,
        child_count: 0,
    });
    let mut builder = Builder {
        source: source.as_bytes(),
        tokens,
        pending: 0,
        next: 0,
        nodes,
        parent: 0,
        previous: NO_NODE,
        end: 0,
        broken: !parsed.errors().is_empty(),
        spine: Vec::new(),
    };
    builder.skip_trivia();
    for statement in &parsed.syntax().body {
        builder.statement(statement);
    }
    builder.flush();
    let mut nodes = builder.nodes;
    let after = offset(nodes.len());
    let start = nodes.get(1).map_or(end, |node| node.start);
    nodes[0].after = after;
    nodes[0].start = start;
    let mut lines = Vec::with_capacity(source.len() / 32 + 1);
    lines.push(0);
    lines.extend(memchr::memchr_iter(b'\n', source.as_bytes()).map(|at| offset(at + 1)));
    SyntaxView {
        nodes,
        lines,
        error_count: parsed.errors().len(),
    }
}

struct Builder<'s> {
    source: &'s [u8],
    tokens: &'s [Token],
    /// The first token whose comment or continuation has no node yet.
    pending: usize,
    /// The next token that is not trivia.
    next: usize,
    nodes: Vec<SyntaxNode>,
    parent: u32,
    /// The last child of `parent` so far.
    previous: u32,
    /// Where the last token with a node ends.
    end: u32,
    broken: bool,
    spine: Vec<Spine<'s>>,
}

/// What [`Builder::close`] restores: the parent of the opened node, and the node itself.
#[derive(Clone, Copy)]
struct Open {
    parent: u32,
    node: u32,
}

fn start_of(ranged: &impl Ranged) -> u32 {
    ranged.start().to_u32()
}

fn end_of(ranged: &impl Ranged) -> u32 {
    ranged.end().to_u32()
}

fn is_trivia(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::NonLogicalNewline
            | TokenKind::Newline
            | TokenKind::Indent
            | TokenKind::Dedent
            | TokenKind::Comment
    )
}

impl Builder<'_> {
    fn skip_trivia(&mut self) {
        while self
            .tokens
            .get(self.next)
            .is_some_and(|token| is_trivia(token.kind()))
        {
            self.next += 1;
        }
    }

    fn peek(&self) -> TokenKind {
        self.tokens
            .get(self.next)
            .map_or(TokenKind::EndOfFile, Token::kind)
    }

    fn peek_start(&self) -> u32 {
        self.tokens
            .get(self.next)
            .map_or_else(|| offset(self.source.len()), start_of)
    }

    /// Whether a parenthesis that no syntax node owns comes before `start`.
    fn at_paren_before(&self, start: u32) -> bool {
        self.peek() == TokenKind::Lpar && self.peek_start() < start
    }

    /// Drops the tokens before `start` that error recovery left without a syntax node.
    fn recover_to(&mut self, start: u32) {
        if self.broken {
            while self.next < self.tokens.len() && self.peek_start() < start {
                self.next += 1;
                self.skip_trivia();
            }
        }
    }

    fn push(&mut self, kind: SynKind, field: SynField, extra: bool, start: u32, end: u32) -> u32 {
        let id = offset(self.nodes.len());
        let named = kind.is_named();
        self.nodes.push(SyntaxNode {
            kind,
            field,
            flags: if named { NAMED } else { 0 } | if extra { EXTRA } else { 0 },
            start,
            end,
            parent: self.parent,
            after: id + 1,
            previous: self.previous,
            child_count: 0,
        });
        let parent = &mut self.nodes[self.parent as usize];
        parent.child_count += 1;
        if named {
            parent.flags |= HAS_NAMED;
        }
        self.previous = id;
        id
    }

    fn leaf(&mut self, kind: SynKind, field: SynField, start: u32, end: u32) {
        self.push(kind, field, false, start, end);
        self.end = end;
    }

    /// Adds the backslash continuations between the last token and `to`. Ruff has no token for
    /// them.
    fn continuations(&mut self, to: u32) {
        if to <= self.end.saturating_add(1) {
            return;
        }
        let (mut at, to) = (self.end as usize, to as usize);
        while let Some(found) = self
            .source
            .get(at..to)
            .and_then(|gap| memchr::memchr2(b'\\', b'#', gap))
        {
            let start = at + found;
            if self.source[start] == b'#' {
                return;
            }
            let mut end = start + 1;
            if self.source.get(end) == Some(&b'\r') {
                end += 1;
            }
            if self.source.get(end) == Some(&b'\n') {
                let (start, end) = (offset(start), offset(end + 1));
                self.push(SynKind::LineContinuation, SynField::None, true, start, end);
                self.end = end;
            }
            at = end + 1;
        }
    }

    /// Adds a comment. In the grammar only a line feed ends one, so a carriage return belongs to it.
    fn comment(&mut self, comment: &Token) {
        let (start, mut end) = (start_of(comment), end_of(comment));
        if self.source[end as usize..].starts_with(b"\r\n") {
            end += 1;
        }
        self.continuations(start);
        self.push(SynKind::Comment, SynField::None, true, start, end);
        self.end = end;
    }

    /// Adds the comments and continuations before the next token. The tree-sitter scanner swallows
    /// a continuation while it looks for the start of a string.
    fn flush(&mut self) {
        while self.pending < self.next {
            let token = self.tokens[self.pending];
            if token.kind() == TokenKind::Comment {
                self.comment(&token);
            }
            self.pending += 1;
        }
        if !matches!(
            self.peek(),
            TokenKind::EndOfFile
                | TokenKind::String
                | TokenKind::FStringStart
                | TokenKind::TStringStart
        ) {
            self.continuations(self.peek_start());
        }
    }

    fn open(&mut self, kind: SynKind, field: SynField) -> Open {
        self.flush();
        let start = self.peek_start();
        self.enter(kind, field, start)
    }

    fn enter(&mut self, kind: SynKind, field: SynField, start: u32) -> Open {
        let parent = self.parent;
        let node = self.push(kind, field, false, start, start);
        self.parent = node;
        self.previous = NO_NODE;
        Open { parent, node }
    }

    fn close(&mut self, open: Open) {
        let after = offset(self.nodes.len());
        let node = &mut self.nodes[open.node as usize];
        self.end = self.end.max(node.start);
        node.after = after;
        node.end = self.end;
        self.previous = open.node;
        self.parent = open.parent;
    }

    fn advance(&mut self) {
        self.next += 1;
        self.pending = self.next;
        self.skip_trivia();
    }

    fn token_as(&mut self, kind: SynKind, field: SynField) {
        self.flush();
        let Some(token) = self.tokens.get(self.next) else {
            return;
        };
        self.leaf(kind, field, start_of(token), end_of(token));
        self.advance();
    }

    fn token(&mut self) {
        self.token_in(SynField::None);
    }

    fn token_in(&mut self, field: SynField) {
        self.token_as(token_kind(self.peek()), field);
    }

    /// Takes the next token when it is `kind`. Error recovery can leave it out.
    fn expect(&mut self, kind: TokenKind) {
        if self.peek() == kind {
            self.token();
        }
    }

    fn commas(&mut self) {
        self.commas_in(SynField::None);
    }

    fn commas_in(&mut self, field: SynField) {
        while self.peek() == TokenKind::Comma {
            self.token_in(field);
        }
    }

    fn identifier(&mut self, field: SynField) {
        self.token_as(SynKind::Identifier, field);
    }

    /// The indentation of `at`, when only whitespace comes before it on its line.
    fn indentation(&self, at: u32) -> Option<u32> {
        let before = &self.source[..at as usize];
        let line = &before[memchr::memrchr(b'\n', before).map_or(0, |newline| newline + 1)..];
        let mut width = 0;
        for byte in line {
            match byte {
                b' ' => width += 1,
                b'\t' => width += 8,
                b'\r' | 0x0c => width = 0,
                _ => return None,
            }
        }
        Some(width)
    }

    /// Adds the comments that the tree-sitter scanner keeps before it ends a block of this
    /// indentation, or before it ends the line when there is none.
    fn trailing_comments(&mut self, block: Option<u32>) {
        while self.pending < self.next {
            let token = self.tokens[self.pending];
            if token.kind() == TokenKind::Comment {
                let inside = self
                    .indentation(start_of(&token))
                    .is_none_or(|width| block.is_some_and(|block| width >= block));
                if !inside {
                    return;
                }
                self.comment(&token);
            }
            self.pending += 1;
        }
    }
}
