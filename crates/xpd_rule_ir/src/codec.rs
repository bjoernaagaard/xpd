//! The binary form of a [`RuleProgram`] and a [`ClassificationReport`].
//!
//! `xpd_rules` writes it at build time and reads it back at run time, always with the same version
//! of this crate, so the form has no version of its own. Numbers take one byte for each seven bits,
//! and lists start with their length.

use xpd_wire::Severity;

use crate::atoms::{AtomId, AtomTable};
use crate::classify::{ClassificationReport, CompileTier, DocumentTier};
use crate::fix::{
    Expansion, LetterCase, Rewriter, Separator, Template, TemplateFix, TemplatePart, TextChange,
    Transform, Variable,
};
use crate::kinds::{FieldId, KindId, KindSet};
use crate::program::{
    AnchorEntry, CallId, CaptureId, CaptureSetId, Check, DocumentId, KindSetId, MatcherOp, MemoId,
    OpId, OpInfo, PackId, Pattern, PatternId, PatternNode, PrefixSetId, RegexId, RuleDocument,
    RuleProgram, Run, Stop, TextPattern, TextSet, TextSetId,
};

/// A value with a binary form.
trait Code: Sized {
    fn encode(&self, out: &mut Vec<u8>);
    /// Reads a value from the start of `input` and moves `input` past it.
    fn decode(input: &mut &[u8]) -> Option<Self>;
}

impl Code for u8 {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(*self);
    }

    fn decode(input: &mut &[u8]) -> Option<Self> {
        input.split_off_first().copied()
    }
}

impl Code for u32 {
    fn encode(&self, out: &mut Vec<u8>) {
        let mut rest = *self;
        while rest >= 0x80 {
            out.push((rest & 0x7f) as u8 | 0x80);
            rest >>= 7;
        }
        out.push((rest & 0x7f) as u8);
    }

    fn decode(input: &mut &[u8]) -> Option<Self> {
        let mut value = 0;
        for shift in (0..32).step_by(7) {
            let byte = u8::decode(input)?;
            value |= Self::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return Some(value);
            }
        }
        None
    }
}

impl Code for u16 {
    fn encode(&self, out: &mut Vec<u8>) {
        u32::from(*self).encode(out);
    }

    fn decode(input: &mut &[u8]) -> Option<Self> {
        u32::decode(input)?.try_into().ok()
    }
}

impl Code for i32 {
    fn encode(&self, out: &mut Vec<u8>) {
        self.cast_unsigned().encode(out);
    }

    fn decode(input: &mut &[u8]) -> Option<Self> {
        Some(u32::decode(input)?.cast_signed())
    }
}

impl Code for bool {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(u8::from(*self));
    }

    fn decode(input: &mut &[u8]) -> Option<Self> {
        match u8::decode(input)? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }
}

fn encode_length(length: usize, out: &mut Vec<u8>) {
    u32::try_from(length)
        .expect("a table has less than 2^32 entries")
        .encode(out);
}

impl Code for String {
    fn encode(&self, out: &mut Vec<u8>) {
        encode_length(self.len(), out);
        out.extend_from_slice(self.as_bytes());
    }

    fn decode(input: &mut &[u8]) -> Option<Self> {
        let length = u32::decode(input)? as usize;
        let bytes = input.split_off(..length)?;
        std::str::from_utf8(bytes).ok().map(str::to_owned)
    }
}

impl<T: Code> Code for Vec<T> {
    fn encode(&self, out: &mut Vec<u8>) {
        encode_length(self.len(), out);
        for item in self {
            item.encode(out);
        }
    }

    fn decode(input: &mut &[u8]) -> Option<Self> {
        let length = u32::decode(input)? as usize;
        let mut items = Self::with_capacity(length.min(input.len()));
        for _ in 0..length {
            items.push(T::decode(input)?);
        }
        Some(items)
    }
}

impl<T: Code> Code for Option<T> {
    fn encode(&self, out: &mut Vec<u8>) {
        self.is_some().encode(out);
        if let Some(value) = self {
            value.encode(out);
        }
    }

    fn decode(input: &mut &[u8]) -> Option<Self> {
        Some(if bool::decode(input)? {
            Some(T::decode(input)?)
        } else {
            None
        })
    }
}

macro_rules! code_tuple {
    ($($name:ident,)*) => {
        $(impl Code for $name {
            fn encode(&self, out: &mut Vec<u8>) {
                self.0.encode(out);
            }

            fn decode(input: &mut &[u8]) -> Option<Self> {
                Code::decode(input).map(Self)
            }
        })*
    };
}

code_tuple! {
    AtomId, CallId, CaptureId, CaptureSetId, DocumentId, FieldId, KindId, KindSetId, MemoId, OpId, PackId,
    PatternId, PrefixSetId, RegexId, TextSetId,
}

macro_rules! code_struct {
    ($($name:ident { $($field:ident),* $(,)? })*) => {
        $(impl Code for $name {
            fn encode(&self, out: &mut Vec<u8>) {
                $(self.$field.encode(out);)*
            }

            fn decode(input: &mut &[u8]) -> Option<Self> {
                Some(Self { $($field: Code::decode(input)?),* })
            }
        })*
    };
}

code_struct! {
    Run { start, len }
    OpInfo { kinds, memo }
    Check { capture, test }
    Pattern { root_kind, node }
    TextSet { members, shortest, longest }
    TextPattern { pattern, literals, anchored }
    RuleDocument { pack, rule, position, severity, matcher, required, fix, rewriters }
    TemplateFix { template, transforms, expand_start, expand_end }
    Template { head, parts }
    TemplatePart { variable, indent, tail }
    Transform { name, source, change }
    Expansion { then, stop }
    Rewriter { matcher, fix }
    AnchorEntry { kind, anchor, documents }
    DocumentTier { rule, document, tier, reason }
    ClassificationReport { documents }
    RuleProgram {
        packs, documents, atoms, token_atoms, captures, capture_sets, ops, infos, operands, kind_sets, checks,
        calls, patterns, text_sets, prefixes, regexes, required, dispatch, by_kind, by_anchor,
        memo_count,
    }
}

macro_rules! code_enum {
    ($($name:ident { $($tag:literal => $variant:ident $(($value:ident))? $({ $($field:ident),* })?,)* })*) => {
        $(impl Code for $name {
            fn encode(&self, out: &mut Vec<u8>) {
                match self {
                    $(Self::$variant $(($value))? $({ $($field),* })? => {
                        out.push($tag);
                        $($value.encode(out);)?
                        $($($field.encode(out);)*)?
                    })*
                }
            }

            fn decode(input: &mut &[u8]) -> Option<Self> {
                Some(match u8::decode(input)? {
                    $($tag => {
                        $(let $value = Code::decode(input)?;)?
                        $($(let $field = Code::decode(input)?;)*)?
                        Self::$variant $(($value))? $({ $($field),* })?
                    })*
                    _ => return None,
                })
            }
        })*
    };
}

code_enum! {
    Severity {
        0 => Off,
        1 => Hint,
        2 => Info,
        3 => Warning,
        4 => Error,
    }
    CompileTier {
        0 => Compiled,
        1 => Interpreted,
        2 => Native,
    }
    Stop {
        0 => Neighbor,
        1 => End,
        2 => At(rule),
    }
    MatcherOp {
        0 => Kind(kind),
        1 => KindIn(kinds),
        2 => Pattern(pattern),
        3 => TextIn(texts),
        4 => TailIn { names, dotted },
        5 => PrefixIn(prefixes),
        6 => Regex(regex),
        7 => NthChild { step, offset, of, from_end },
        8 => Has { then, stop, field },
        9 => Inside { then, stop, field },
        10 => Follows { then, stop },
        11 => Precedes { then, stop },
        12 => All(run),
        13 => Any(run),
        14 => Not(test),
        15 => Where { then, checks },
        16 => Call(call),
        17 => Scope(test),
        18 => Template { body, exports },
        19 => Argument { test, exports },
    }
    Variable {
        0 => One(capture),
        1 => Many(capture),
        2 => Made(capture),
    }
    TextChange {
        0 => Replace { pattern, by },
        1 => Substring { start, end },
        2 => Convert { case, separators },
        3 => Rewrite { rewriters, join },
    }
    LetterCase {
        0 => Lower,
        1 => Upper,
        2 => Capitalize,
        3 => Camel,
        4 => Snake,
        5 => Kebab,
        6 => Pascal,
    }
    Separator {
        0 => CaseChange,
        1 => Dash,
        2 => Dot,
        3 => Slash,
        4 => Space,
        5 => Underscore,
    }
    PatternNode {
        0 => Capture { capture, named },
        1 => Any { named },
        2 => Rest { capture },
        3 => Leaf { kind, named, text },
        4 => Node { kind, children },
    }
}

impl Code for KindSet {
    fn encode(&self, out: &mut Vec<u8>) {
        let kinds: Vec<KindId> = self.iter().collect();
        kinds.encode(out);
    }

    fn decode(input: &mut &[u8]) -> Option<Self> {
        let length = u32::decode(input)? as usize;
        Some(
            input
                .split_off(..length)?
                .iter()
                .copied()
                .map(KindId)
                .collect(),
        )
    }
}

impl Code for AtomTable {
    fn encode(&self, out: &mut Vec<u8>) {
        let (text, ends) = self.parts();
        text.to_owned().encode(out);
        let mut start = 0;
        encode_length(ends.len(), out);
        for end in ends {
            (end - start).encode(out);
            start = *end;
        }
    }

    fn decode(input: &mut &[u8]) -> Option<Self> {
        let text = String::decode(input)?;
        let mut ends = Vec::<u32>::decode(input)?;
        let mut end: u32 = 0;
        for length in &mut ends {
            end = end.checked_add(*length)?;
            *length = end;
        }
        Self::from_parts(text, ends)
    }
}

fn encode(value: &impl Code) -> Vec<u8> {
    let mut out = Vec::new();
    value.encode(&mut out);
    out
}

fn decode<T: Code>(mut bytes: &[u8]) -> Option<T> {
    let value = T::decode(&mut bytes)?;
    bytes.is_empty().then_some(value)
}

impl RuleProgram {
    pub fn to_bytes(&self) -> Vec<u8> {
        encode(self)
    }

    /// Reads what [`RuleProgram::to_bytes`] wrote. `None` when `bytes` is something else.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        decode(bytes)
    }
}

impl ClassificationReport {
    pub fn to_bytes(&self) -> Vec<u8> {
        encode(self)
    }

    /// Reads what [`ClassificationReport::to_bytes`] wrote. `None` when `bytes` is something else.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        decode(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_keep_their_value() {
        for number in [0, 1, 127, 128, 16_383, 16_384, u32::MAX] {
            assert_eq!(decode(&encode(&number)), Some(number));
        }
        for number in [0, -1, i32::MIN, i32::MAX] {
            assert_eq!(decode(&encode(&number)), Some(number));
        }
        assert_eq!(decode::<u16>(&encode(&70_000_u32)), None);
    }

    #[test]
    fn a_program_reads_back_as_written() {
        let mut atoms = AtomTable::default();
        let text = atoms.intern("read_csv");
        let run = Run { start: 0, len: 1 };
        let program = RuleProgram {
            packs: vec!["pandas".to_owned()],
            documents: vec![RuleDocument {
                pack: PackId(0),
                rule: "slow-read".to_owned(),
                position: 1,
                severity: Severity::Warning,
                matcher: OpId(1),
                required: vec![run],
                fix: Some(TemplateFix {
                    template: Template {
                        head: "f(".to_owned(),
                        parts: vec![TemplatePart {
                            variable: Variable::Made(CaptureId(2)),
                            indent: 4,
                            tail: ")".to_owned(),
                        }],
                    },
                    transforms: vec![Transform {
                        name: CaptureId(2),
                        source: Variable::Many(CaptureId(1)),
                        change: TextChange::Convert {
                            case: LetterCase::Snake,
                            separators: Some(vec![Separator::Dash]),
                        },
                    }],
                    expand_start: None,
                    expand_end: Some(Expansion {
                        then: OpId(0),
                        stop: Stop::End,
                    }),
                }),
                rewriters: Vec::new(),
            }],
            atoms,
            ops: vec![
                MatcherOp::KindIn(KindSetId(1)),
                MatcherOp::Has {
                    then: OpId(0),
                    stop: Stop::At(OpId(0)),
                    field: Some(FieldId(4)),
                },
            ],
            kind_sets: vec![KindSet::ALL, [KindId(3), KindId(200)].into_iter().collect()],
            infos: vec![OpInfo {
                kinds: KindSetId(1),
                memo: Some(MemoId(0)),
            }],
            patterns: vec![Pattern {
                root_kind: None,
                node: PatternNode::Node {
                    kind: KindId(9),
                    children: vec![
                        PatternNode::Rest { capture: None },
                        PatternNode::Leaf {
                            kind: KindId(1),
                            named: true,
                            text,
                        },
                    ],
                },
            }],
            required: vec![text],
            memo_count: 1,
            ..RuleProgram::default()
        };
        let bytes = program.to_bytes();
        assert_eq!(RuleProgram::from_bytes(&bytes), Some(program));
        assert_eq!(RuleProgram::from_bytes(&bytes[1..]), None);
        assert_eq!(RuleProgram::from_bytes(&bytes[..bytes.len() - 1]), None);
    }
}
