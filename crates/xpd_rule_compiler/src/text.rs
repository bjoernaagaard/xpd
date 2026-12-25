//! Turns regular expressions that name a few texts into set lookups.

use regex_automata::meta::Regex;
use regex_syntax::hir::literal::Extractor;
use regex_syntax::hir::{Class, Hir, HirKind, Look};
use xpd_rule_ir::TextPattern;

/// The most texts that one expression may stand for.
const MAX_TEXTS: usize = 2048;
/// The most prefixes that a test tries one after the other.
const MAX_PREFIXES: usize = 32;
/// The most literals to look for before an expression runs. When a match can begin with more, only
/// the start that they share counts.
const MAX_LITERALS: usize = 16;
/// The most characters of a class that count as separate texts.
const MAX_CLASS: u32 = 64;

/// What a regular expression asks of a text.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TextTest {
    /// The text is one of these.
    In(Vec<String>),
    /// The part after the last dot is one of these. With `dotted`, there must be a dot.
    Tail { names: Vec<String>, dotted: bool },
    /// The text starts with one of these.
    Prefix(Vec<String>),
    /// Anything else.
    Regex(TextPattern),
}

impl TextTest {
    pub(crate) fn of(pattern: &str) -> Result<Self, String> {
        let hir = regex_syntax::parse(pattern).map_err(|error| error.to_string())?;
        if let Some(test) = Self::classify(&hir) {
            return Ok(test);
        }
        Regex::new(pattern).map_err(|error| error.to_string())?;
        let anchored = hir.properties().look_set_prefix().contains(Look::Start);
        Ok(Self::Regex(TextPattern {
            pattern: pattern.to_owned(),
            literals: first_literals(&hir, anchored).unwrap_or_default(),
            anchored,
        }))
    }

    fn classify(hir: &Hir) -> Option<Self> {
        let mut parts = Vec::new();
        flatten(hir, &mut parts);
        let (first, last) = (*parts.first()?, *parts.last()?);
        let anchored_end = is_look(last, Look::End);
        if is_look(first, Look::Start) {
            if anchored_end {
                return texts(&parts[1..parts.len() - 1]).map(Self::In);
            }
            let prefixes = texts(&parts[1..])?;
            return (prefixes.len() <= MAX_PREFIXES).then_some(Self::Prefix(prefixes));
        }
        if !anchored_end {
            return None;
        }
        let body = &parts[..parts.len() - 1];
        let (names, dotted) = if is_start_or_dot(body.first()?) {
            (texts(&body[1..])?, false)
        } else {
            let names = texts(body)?
                .iter()
                .map(|text| text.strip_prefix('.').map(str::to_owned))
                .collect::<Option<_>>()?;
            (names, true)
        };
        names
            .iter()
            .all(|name| !name.is_empty() && !name.contains('.'))
            .then_some(Self::Tail { names, dotted })
    }
}

/// Texts of which every match begins with one, when there are few. A text that another one covers
/// is left out.
fn first_literals(hir: &Hir, anchored: bool) -> Option<Vec<String>> {
    let found = Extractor::new().extract(hir);
    let literals = found.literals()?.iter().map(|literal| {
        let text = std::str::from_utf8(literal.as_bytes()).ok()?;
        (!text.is_empty()).then(|| text.to_owned())
    });
    let mut literals = literals.collect::<Option<Vec<String>>>()?;
    literals.sort_by_key(String::len);
    let mut kept: Vec<String> = Vec::new();
    for literal in literals {
        let covered = kept.iter().any(|kept| {
            if anchored {
                literal.starts_with(kept)
            } else {
                literal.contains(kept)
            }
        });
        if !covered {
            kept.push(literal);
        }
    }
    if kept.len() > MAX_LITERALS {
        let start = kept.into_iter().reduce(|start, literal| {
            let same = start.char_indices().zip(literal.chars());
            let same = same.take_while(|((_, left), right)| left == right).count();
            start.chars().take(same).collect()
        });
        kept = start
            .into_iter()
            .filter(|start| !start.is_empty())
            .collect();
    }
    Some(kept)
}

fn is_look(hir: &Hir, look: Look) -> bool {
    matches!(hir.kind(), HirKind::Look(found) if *found == look)
}

/// Whether `hir` is `(^|\.)`.
fn is_start_or_dot(mut hir: &Hir) -> bool {
    while let HirKind::Capture(capture) = hir.kind() {
        hir = &capture.sub;
    }
    let HirKind::Alternation(options) = hir.kind() else {
        return false;
    };
    let is_dot = |option: &Hir| matches!(option.kind(), HirKind::Literal(text) if &*text.0 == b".");
    options.len() == 2
        && options.iter().any(|option| is_look(option, Look::Start))
        && options.iter().any(is_dot)
}

fn flatten<'h>(hir: &'h Hir, parts: &mut Vec<&'h Hir>) {
    match hir.kind() {
        HirKind::Concat(members) => {
            for member in members {
                flatten(member, parts);
            }
        }
        HirKind::Capture(capture) if matches!(capture.sub.kind(), HirKind::Concat(_)) => {
            flatten(&capture.sub, parts);
        }
        _ => parts.push(hir),
    }
}

/// Every text that the parts match one after the other, when there are few.
fn texts(parts: &[&Hir]) -> Option<Vec<String>> {
    let mut all = vec![String::new()];
    for part in parts {
        let next = texts_of(part)?;
        if all.len() * next.len() > MAX_TEXTS {
            return None;
        }
        all = all
            .iter()
            .flat_map(|start| next.iter().map(move |end| format!("{start}{end}")))
            .collect();
    }
    Some(all)
}

fn texts_of(hir: &Hir) -> Option<Vec<String>> {
    match hir.kind() {
        HirKind::Empty => Some(vec![String::new()]),
        HirKind::Literal(literal) => {
            let text = std::str::from_utf8(&literal.0).ok()?;
            Some(vec![text.to_owned()])
        }
        HirKind::Class(Class::Unicode(class)) => {
            let ranges = class.ranges();
            let size: u32 = ranges
                .iter()
                .map(|range| u32::from(range.end()) - u32::from(range.start()) + 1)
                .sum();
            (size <= MAX_CLASS).then(|| {
                let characters = ranges.iter().flat_map(|range| range.start()..=range.end());
                characters.map(String::from).collect()
            })
        }
        HirKind::Capture(capture) => texts_of(&capture.sub),
        HirKind::Concat(members) => texts(&members.iter().collect::<Vec<_>>()),
        HirKind::Alternation(options) => {
            let mut all = Vec::new();
            for option in options {
                all.extend(texts_of(option)?);
            }
            (all.len() <= MAX_TEXTS).then_some(all)
        }
        HirKind::Repetition(repetition) if (repetition.min, repetition.max) == (0, Some(1)) => {
            let mut all = texts_of(&repetition.sub)?;
            all.push(String::new());
            Some(all)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|text| (*text).to_owned()).collect()
    }

    #[test]
    fn expressions_that_name_texts_become_sets() {
        for (pattern, test) in [
            ("^(a|b)c$", TextTest::In(owned(&["ac", "bc"]))),
            ("^np(\\.x)?$", TextTest::In(owned(&["np.x", "np"]))),
            (
                "(^|\\.)(fit|score)$",
                TextTest::Tail {
                    names: owned(&["fit", "score"]),
                    dotted: false,
                },
            ),
            (
                "\\.(?:loc|at)$",
                TextTest::Tail {
                    names: owned(&["loc", "at"]),
                    dotted: true,
                },
            ),
            ("^test_", TextTest::Prefix(owned(&["test_"]))),
        ] {
            assert_eq!(TextTest::of(pattern), Ok(test), "{pattern}");
        }
        assert!(TextTest::of("(").is_err());
    }

    #[test]
    fn other_expressions_keep_the_texts_that_they_begin_with() {
        for (pattern, literals, anchored) in [
            ("^np\\.(a|b)(\\.\\w+)*$", &["np.a", "np.b"][..], true),
            ("a$", &["a"], false),
            ("(^|\\.)a\\.b$", &["a.b"], false),
            ("(?m)^ab$", &["ab"], false),
            ("^\\w+$", &[], true),
            ("b*a$", &["b", "a"], false),
            ("\\w*a$", &[], false),
            ("^np\\.([a-e][f-i])+$", &["np."], true),
        ] {
            let Ok(TextTest::Regex(found)) = TextTest::of(pattern) else {
                panic!("{pattern} should stay an expression");
            };
            assert_eq!(found.literals, literals, "{pattern}");
            assert_eq!(found.anchored, anchored, "{pattern}");
        }
    }
}
