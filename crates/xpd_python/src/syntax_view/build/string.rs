//! String literals and their contents.

use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{InterpolatedElement, InterpolatedStringElement, InterpolatedStringElements};

use super::{Builder, end_of, start_of};
use crate::syntax_view::{SynField, SynKind, offset};

/// How the contents of a string spell their characters.
#[derive(Clone, Copy)]
struct Spelling {
    raw: bool,
    bytes: bool,
    interpolated: bool,
}

impl Spelling {
    fn of(prefix: &[u8], interpolated: bool) -> Self {
        let has = |letter: u8| prefix.iter().any(|byte| byte.eq_ignore_ascii_case(&letter));
        Self {
            raw: has(b'r'),
            bytes: has(b'b'),
            interpolated,
        }
    }
}

/// Whether a raw literal holds only backslash pairs. The grammar gives it no `string_content`, and
/// its `string_end` covers the pairs.
fn only_backslash_pairs(mut content: &[u8], quote: u8) -> bool {
    while let [b'\\', rest @ ..] = content {
        content = match rest {
            [next, after @ ..] if [quote, b'\\', b'\n'].contains(next) => after,
            after => after,
        };
    }
    content.is_empty()
}

/// The length of the escape sequence at the start of `text`, or `None` when it is not one.
fn escape_length(text: &[u8], bytes: bool) -> Option<usize> {
    let hexadecimal = |digits: usize| {
        text.get(2..2 + digits)?
            .iter()
            .all(u8::is_ascii_hexdigit)
            .then_some(2 + digits)
    };
    match text.get(1)? {
        b'u' if !bytes => hexadecimal(4),
        b'U' if !bytes => hexadecimal(8),
        b'x' => hexadecimal(2),
        byte if byte.is_ascii_digit() => {
            let digits = text[1..].iter().take(3);
            Some(1 + digits.take_while(|byte| byte.is_ascii_digit()).count())
        }
        b'\r' if text.get(2) == Some(&b'\n') => Some(3),
        b'\n' | b'\'' | b'"' | b'a' | b'b' | b'f' | b'r' | b'n' | b't' | b'v' | b'\\' => Some(2),
        b'N' if !bytes && text.get(2) == Some(&b'{') => {
            let name = memchr::memchr(b'}', &text[3..])?;
            (name > 0).then_some(name + 4)
        }
        _ => None,
    }
}

impl<'s> Builder<'s> {
    pub(super) fn token_text(&self) -> &'s [u8] {
        self.tokens.get(self.next).map_or(&[], |token| {
            &self.source[start_of(token) as usize..end_of(token) as usize]
        })
    }

    /// The parts of one literal. Two or more form a `concatenated_string`.
    pub(super) fn strings<T>(
        &mut self,
        mut parts: impl Iterator<Item = T>,
        field: SynField,
        mut add: impl FnMut(&mut Self, T, SynField),
    ) {
        let Some(first) = parts.next() else { return };
        let Some(second) = parts.next() else {
            add(self, first, field);
            return;
        };
        let whole = self.open(SynKind::ConcatenatedString, field);
        for part in [first, second].into_iter().chain(parts) {
            add(self, part, SynField::None);
        }
        self.close(whole);
    }

    pub(super) fn string(&mut self, field: SynField) {
        let text = self.token_text();
        if self.peek() != TokenKind::String {
            return;
        }
        let Some(prefix) = text.iter().position(|byte| matches!(byte, b'"' | b'\'')) else {
            return;
        };
        let quote = text[prefix];
        let quotes = if text.len() >= prefix + 6 && text[prefix..].starts_with(&[quote; 3]) {
            3
        } else {
            1
        };
        let open = self.open(SynKind::String, field);
        let start = self.peek_start() as usize;
        let content = start + prefix + quotes;
        let end = start + text.len();
        let closed = text[prefix + quotes..].ends_with(&text[prefix..prefix + quotes]);
        let mut content_end = if closed { end - quotes } else { end };
        let spelling = Spelling::of(&text[..prefix], false);
        if spelling.raw && only_backslash_pairs(&self.source[content..content_end], quote) {
            content_end = content;
        }
        self.leaf(
            SynKind::StringStart,
            SynField::None,
            offset(start),
            offset(content),
        );
        if content_end > content {
            self.content(offset(content), offset(content_end), spelling);
        }
        self.leaf(
            SynKind::StringEnd,
            SynField::None,
            offset(content_end),
            offset(end),
        );
        self.advance();
        self.close(open);
    }

    /// A `string_content` node with its escapes.
    fn content(&mut self, start: u32, end: u32, spelling: Spelling) {
        let open = self.enter(SynKind::StringContent, SynField::None, start);
        let source = self.source;
        let text = &source[..end as usize];
        let mut at = start as usize;
        while let Some(found) = memchr::memchr3(b'\\', b'{', b'}', &text[at..]) {
            let from = at + found;
            at = from + 1;
            let (kind, length) = if text[from] != b'\\' {
                if !spelling.interpolated || text.get(at) != Some(&text[from]) {
                    continue;
                }
                (SynKind::EscapeInterpolation, 2)
            } else {
                if spelling.raw {
                    continue;
                }
                let Some(length) = escape_length(&text[from..], spelling.bytes) else {
                    continue;
                };
                (SynKind::EscapeSequence, length)
            };
            at = from + length;
            self.push(kind, SynField::None, false, offset(from), offset(at));
        }
        self.end = end;
        self.close(open);
    }

    fn skip_literal_tokens(&mut self) {
        while matches!(
            self.peek(),
            TokenKind::FStringMiddle | TokenKind::TStringMiddle
        ) {
            self.advance();
        }
    }

    pub(super) fn interpolated_string(
        &mut self,
        elements: &'s InterpolatedStringElements,
        field: SynField,
    ) {
        if !matches!(
            self.peek(),
            TokenKind::FStringStart | TokenKind::TStringStart
        ) {
            return;
        }
        let open = self.open(SynKind::String, field);
        let spelling = Spelling::of(self.token_text(), true);
        self.token_as(SynKind::StringStart, SynField::None);
        for element in elements {
            match element {
                InterpolatedStringElement::Literal(literal) => {
                    if start_of(literal) >= self.end {
                        self.content(start_of(literal), end_of(literal), spelling);
                    }
                    self.skip_literal_tokens();
                }
                InterpolatedStringElement::Interpolation(element) => {
                    self.interpolation(element, SynKind::Interpolation);
                }
            }
        }
        if matches!(self.peek(), TokenKind::FStringEnd | TokenKind::TStringEnd) {
            self.token_as(SynKind::StringEnd, SynField::None);
        }
        self.close(open);
    }

    fn interpolation(&mut self, element: &'s InterpolatedElement, kind: SynKind) {
        self.recover_to(start_of(element));
        let open = self.open(kind, SynField::None);
        self.expect(TokenKind::Lbrace);
        self.value(&element.expression, SynField::Expression);
        self.expect(TokenKind::Equal);
        if self.peek() == TokenKind::Exclamation {
            let start = self.peek_start();
            self.advance();
            if self.peek() == TokenKind::Identifier {
                let end = self.peek_start() + offset(self.token_text().len());
                self.leaf(
                    SynKind::TypeConversion,
                    SynField::TypeConversion,
                    start,
                    end,
                );
                self.advance();
            }
        }
        if let Some(format) = &element.format_spec {
            let specifier = self.open(SynKind::FormatSpecifier, SynField::FormatSpecifier);
            self.expect(TokenKind::Colon);
            for element in &format.elements {
                match element {
                    InterpolatedStringElement::Literal(literal) => {
                        self.skip_literal_tokens();
                        self.end = self.end.max(end_of(literal));
                    }
                    InterpolatedStringElement::Interpolation(element) => {
                        self.interpolation(element, SynKind::FormatExpression);
                    }
                }
            }
            self.close(specifier);
        }
        self.expect(TokenKind::Rbrace);
        self.close(open);
    }
}
