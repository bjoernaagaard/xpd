//! Parses code patterns such as `$DF.append($$$ARGS)`.

use std::collections::BTreeSet;

use xpd_python::{SynKind, SyntaxView, kind_id};
use xpd_rule_ir::{CaptureId, KindId, Pattern, PatternNode};

use crate::share::Shared;

/// The character that stands for `$` while Python parses a pattern. It can start a name.
const SIGIL: char = 'µ';

pub(crate) fn kind_number(kind: SynKind) -> KindId {
    KindId(u8::try_from(kind.id()).expect("the grammar has less than 256 kinds"))
}

/// Replaces each `$` that starts a metavariable, as ast-grep does for Python.
fn with_sigils(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len() + 8);
    let mut dollars = 0;
    let flush = |out: &mut String, dollars: &mut usize, next: Option<char>| {
        let starts_name = next.is_some_and(|next| matches!(next, 'A'..='Z' | '_'));
        let sigil = if starts_name || *dollars == 3 {
            SIGIL
        } else {
            '$'
        };
        out.extend(std::iter::repeat_n(sigil, *dollars));
        *dollars = 0;
    };
    for character in pattern.chars() {
        if character == '$' {
            dollars += 1;
        } else {
            flush(&mut out, &mut dollars, Some(character));
            out.push(character);
        }
    }
    flush(&mut out, &mut dollars, None);
    out
}

fn is_name(text: &str) -> bool {
    text.starts_with(|first: char| matches!(first, 'A'..='Z' | '_'))
        && text
            .chars()
            .all(|next| matches!(next, 'A'..='Z' | '_' | '0'..='9'))
}

struct Reader<'a> {
    view: &'a SyntaxView,
    source: &'a str,
    shared: &'a mut Shared,
    captures: &'a mut BTreeSet<CaptureId>,
}

impl Reader<'_> {
    fn capture(&mut self, name: &str) -> CaptureId {
        let capture = self.shared.capture(name);
        self.captures.insert(capture);
        capture
    }

    fn metavariable(&mut self, text: &str) -> Option<PatternNode> {
        let name = text.strip_prefix(SIGIL)?;
        let Some(name) = name.strip_prefix(SIGIL) else {
            return self.single(name, true);
        };
        let Some(name) = name.strip_prefix(SIGIL) else {
            return self.single(name, false);
        };
        if !name.is_empty() && !is_name(name) {
            return None;
        }
        let anonymous = name.is_empty() || name.starts_with('_');
        Some(PatternNode::Rest {
            capture: (!anonymous).then(|| self.capture(name)),
        })
    }

    fn single(&mut self, name: &str, named: bool) -> Option<PatternNode> {
        if !is_name(name) {
            return None;
        }
        Some(if name.starts_with('_') {
            PatternNode::Any { named }
        } else {
            PatternNode::Capture {
                capture: self.capture(name),
                named,
            }
        })
    }

    fn node(&mut self, index: u32) -> PatternNode {
        let text = self.view.text(index, self.source);
        if let Some(metavariable) = self.metavariable(text) {
            return metavariable;
        }
        let node = self.view.node(index);
        let kind = kind_number(node.kind);
        if node.child_count == 0 {
            return PatternNode::Leaf {
                kind,
                named: node.is_named(),
                text: self.shared.program.atoms.intern(text),
            };
        }
        let view = self.view;
        PatternNode::Node {
            kind,
            children: view.children(index).map(|child| self.node(child)).collect(),
        }
    }
}

/// Parses `source`. The pattern is the first node of the kind `selector`, or without one the
/// innermost node that holds all of the code. The metavariables join `captures`.
pub(crate) fn parse(
    source: &str,
    selector: Option<&str>,
    shared: &mut Shared,
    captures: &mut BTreeSet<CaptureId>,
) -> Result<Pattern, String> {
    let text = with_sigils(source);
    let view = SyntaxView::parse(&text);
    if view.error_count() > 0 {
        return Err(format!("the pattern `{source}` is not valid Python"));
    }
    let (root, root_kind) = if let Some(selector) = selector {
        let kind = kind_id(selector).ok_or_else(|| format!("unknown kind `{selector}`"))?;
        let found = view.nodes().iter().position(|node| node.kind == kind);
        let index = found.ok_or_else(|| format!("`{source}` holds no `{selector}`"))?;
        (crate::share::number(index), Some(kind_number(kind)))
    } else {
        if view.node(SyntaxView::ROOT).child_count != 1 {
            return Err(format!("the pattern `{source}` is not one node"));
        }
        let mut index = SyntaxView::ROOT;
        while view.node(index).child_count == 1 {
            index += 1;
        }
        (index, None)
    };
    let mut reader = Reader {
        view: &view,
        source: &text,
        shared,
        captures,
    };
    let node = reader.node(root);
    if matches!(node, PatternNode::Rest { .. }) {
        return Err(format!("the pattern `{source}` matches a list of nodes"));
    }
    Ok(Pattern { root_kind, node })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dollars_before_names_become_sigils() {
        for (pattern, text) in [
            ("$A + $$B", "µA + µµB"),
            ("f($$$)", "f(µµµ)"),
            ("f($$$ARGS)", "f(µµµARGS)"),
            ("'$5' + $a", "'$5' + $a"),
            ("$_", "µ_"),
            ("a$", "a$"),
        ] {
            assert_eq!(with_sigils(pattern), text);
        }
    }

    #[test]
    fn patterns_that_name_no_single_node_fail() {
        for (source, selector) in [
            ("", None),
            ("a; b", None),
            ("a b", None),
            ("$$$ARGS", None),
            ("a", Some("call")),
            ("a", Some("no_such_kind")),
        ] {
            let (mut shared, mut captures) = (Shared::default(), BTreeSet::new());
            assert!(
                parse(source, selector, &mut shared, &mut captures).is_err(),
                "{source}"
            );
        }
    }
}
