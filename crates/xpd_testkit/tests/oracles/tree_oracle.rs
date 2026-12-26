//! `SyntaxView` against `tree-sitter-python`.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::path::{Path, PathBuf};

use rayon::prelude::*;
use xpd_python::SyntaxView;
use xpd_testkit::corpus;
use xpd_testkit::tree::{Outcome, compare};

/// How many files compare equal, and a line for each file that does not.
fn differences(files: &[(PathBuf, String)]) -> (usize, usize, Vec<String>) {
    let outcomes: Vec<Outcome> = files.par_iter().map(|(_, text)| compare(text)).collect();
    let equal = outcomes
        .iter()
        .filter(|outcome| matches!(outcome, Outcome::Equal))
        .count();
    let rejected = outcomes
        .iter()
        .filter(|outcome| matches!(outcome, Outcome::SyntaxError))
        .count();
    let lines = files
        .iter()
        .zip(&outcomes)
        .filter_map(|((path, text), outcome)| {
            let Outcome::Different(difference) = outcome else {
                return None;
            };
            let [grammar, view] = [&difference.grammar, &difference.view].map(|node| {
                node.as_ref()
                    .map_or("nothing".to_owned(), ToString::to_string)
            });
            let at = (difference.grammar.as_ref().or(difference.view.as_ref()))
                .map_or(0, |node| node.start);
            let line = corpus::line_of(text, at);
            Some(format!("{}:{line}: {grammar} / {view}", path.display()))
        })
        .collect();
    (equal, rejected, lines)
}

#[test]
fn samples_have_the_same_tree() {
    let files = corpus::samples();
    let (equal, rejected, lines) = differences(&files);
    assert!(lines.is_empty(), "{}", lines.join("\n"));
    assert_eq!((equal, rejected), (files.len(), 0));
}

#[test]
fn samples_with_windows_line_ends_have_the_same_tree() {
    let mut files = corpus::samples();
    for (_, text) in &mut files {
        *text = text.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    let (equal, rejected, lines) = differences(&files);
    assert!(lines.is_empty(), "{}", lines.join("\n"));
    assert_eq!((equal, rejected), (files.len(), 0));
}

/// Every node lies in its parent, after its previous sibling, and on character boundaries.
fn assert_well_formed(source: &str) {
    let view = SyntaxView::parse(source);
    for index in 0..u32::try_from(view.nodes().len()).unwrap() {
        let node = view.node(index);
        let range = node.start as usize..node.end as usize;
        assert!(source.get(range).is_some(), "{source:?}: {node:?}");
        if let Some(parent) = node.parent() {
            let parent = view.node(parent);
            assert!(node.after <= parent.after, "{source:?}: {node:?}");
            assert!(
                parent.start <= node.start && node.end <= parent.end,
                "{source:?}: {node:?} in {parent:?}"
            );
        }
        if let Some(previous) = node.previous_sibling() {
            assert!(
                view.node(previous).end <= node.start,
                "{source:?}: {node:?}"
            );
        }
        assert_eq!(view.children(index).count(), node.child_count as usize);
    }
}

#[test]
fn broken_syntax_does_not_panic() {
    for source in [
        "",
        "\n",
        "\\",
        "\\\n",
        "x = = 1",
        "f(",
        "f(a, b=",
        "f(a b)",
        "if x:\npass",
        "def (",
        "def f(a, *, ):",
        "def f(*",
        "class :",
        "class A(:",
        "'open",
        "'''open",
        "f'{",
        "f'{x",
        "f'{x!",
        "f'{x!r",
        "f'{x:",
        "f'{x:{",
        "f'open {x} ",
        "f'''{\n",
        "t'{x!}'",
        "b'\\",
        "r'\\'",
        "'é' 'open é",
        "import",
        "import a.",
        "from",
        "from . import",
        "from .. import (a,",
        "from x import *, a",
        "match x:\n    case",
        "match x:\n    case [a, *",
        "match x:\n    case {'a':",
        "match x:\n    case A(b=",
        "match x:\n",
        "lambda",
        "lambda x, *",
        "lambda: (",
        "x[",
        "x[1:",
        "x[a, b",
        "x.",
        "x..y",
        "a if b",
        "a if b else",
        "not",
        "a not b",
        "a is",
        "a and",
        "[x for",
        "[x for y in",
        "{a: b for",
        "{a:",
        "{**",
        "with",
        "with (a as",
        "with a as b, c",
        "try:\n    pass",
        "try:\npass\nexcept",
        "try:\n    pass\nexcept* as x:",
        "for x in:",
        "for in y: pass",
        "while: pass",
        "x: = 1",
        "x: list[ = 1",
        "x: a | b[",
        "type X[T = ",
        "type X[*",
        "del",
        "global",
        "nonlocal a,",
        "return return",
        "raise from x",
        "assert",
        "@",
        "@x",
        "@x\ny = 1",
        "yield from",
        "await",
        "print 'x'",
        "exec 'x'",
        "0x",
        "1e",
        "1__0",
        "$x",
        "x = ?",
        ") x (",
        "a = (b\nc = d)",
        "  indented",
        "if x:\n    y\n  z",
        "%matplotlib inline",
        "!ls",
        "x\0y",
        "\u{feff}x = 1",
        "x = 1 \\\n  # comment\n",
        "é = \\",
    ] {
        assert_well_formed(source);
    }
}

#[test]
fn a_file_that_ends_early_does_not_panic() {
    let mut by_folder: BTreeMap<PathBuf, String> = BTreeMap::new();
    for (path, text) in corpus::samples() {
        let folder = path.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
        match by_folder.entry(folder) {
            Entry::Vacant(slot) => {
                slot.insert(text);
            }
            Entry::Occupied(mut slot) if text.len() > slot.get().len() => {
                slot.insert(text);
            }
            Entry::Occupied(_) => {}
        }
    }
    let texts: Vec<String> = by_folder.into_values().collect();
    texts.par_iter().for_each(|text| {
        let step = text.len().div_ceil(8).max(1);
        for at in (0..text.len()).step_by(step) {
            if let (Some(start), Some(rest)) = (text.get(..at), text.get(at..)) {
                assert_well_formed(start);
                assert_well_formed(rest);
            }
        }
    });
}

#[test]
fn long_chains_do_not_overflow_the_stack() {
    let sum = vec!["a"; 20_000].join(" + ");
    let calls = format!("x{}", ".f(1)[2]".repeat(5_000));
    for source in [sum, calls] {
        let view = SyntaxView::parse(&source);
        assert_eq!(view.error_count(), 0);
        assert!(view.nodes().len() > 20_000);
    }
}
