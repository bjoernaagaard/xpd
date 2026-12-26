//! Rules from YAML to matches.

use xpd_fix::edit::splice;
use xpd_lint::{Linter, NativeMatch, NativeRule, Rule, Scratch};
use xpd_python::{SynKind, SyntaxView};
use xpd_rule_compiler::{Compiled, Compiler, RuleSource, Utilities, parse_documents};

fn linter(rule: &str, utilities: &str) -> Linter {
    let documents = parse_documents(&format!("language: python\n{rule}")).unwrap();
    let utilities = Utilities::new("test", parse_documents(utilities).unwrap_or_default());
    let mut compiler = Compiler::default();
    let compiled = compiler.add(RuleSource {
        pack: "test",
        rule: "rule",
        position: 0,
        document: &documents[0],
        utilities: &utilities,
    });
    assert!(matches!(compiled, Compiled::Document(_)), "{compiled:?}");
    Linter::new(compiler.finish().0)
}

/// The text of each match of `rule`, with `NAME=text` for each metavariable that holds a node.
fn matches(rule: &str, utilities: &str, source: &str) -> Vec<String> {
    let linter = linter(rule, utilities);
    let packs = linter.packs(|_| true);
    let view = SyntaxView::parse(source);
    let (found, _) = linter.scan(&view, source, &packs, &mut Scratch::default());
    let text = |start: u32, end: u32| &source[start as usize..end as usize];
    found
        .iter()
        .map(|found| {
            let mut parts = vec![text(found.start, found.end).to_owned()];
            for captured in &found.captures {
                if let Some(range) = &captured.range {
                    let name = linter.program().capture_name(captured.capture);
                    parts.push(format!("{name}={}", text(range.start, range.end)));
                }
            }
            parts.join(" ")
        })
        .collect()
}

/// `source` after the fix of the first match of `rule`.
fn fixed(rule: &str, source: &str) -> String {
    let linter = linter(rule, "");
    let packs = linter.packs(|_| true);
    let view = SyntaxView::parse(source);
    let (found, _) = linter.scan(&view, source, &packs, &mut Scratch::default());
    let edit = linter.session(&view, source).fix(&found[0]).unwrap();
    splice(source, &[edit])
}

#[test]
fn a_template_keeps_the_indent_of_what_it_copies() {
    let rule = "rule: { pattern: $F($$$ARGS) }\nfix: |-\n  with $F:\n      run($$$ARGS)";
    let source = "if a:\n    f(\n        # why\n        b,\n    )\n";
    let expected = "if a:\n    with f:\n        run(# why\n        b,)\n";
    assert_eq!(fixed(rule, source), expected);
}

#[test]
fn an_expansion_moves_the_ends_of_a_fix() {
    let rule = r"
rule: { kind: keyword_argument, regex: '^n=' }
fix: { template: '', expandStart: { regex: '^,$' } }";
    assert_eq!(fixed(rule, "f(a, n=1, b=2)\n"), "f(a, b=2)\n");
    assert_eq!(fixed(rule, "f(n=1, b=2)\n"), "f(, b=2)\n");
}

#[test]
fn transforms_can_read_each_other() {
    let rule = r"
rule: { pattern: $F($A) }
transform:
  NAME: { convert: { source: $BARE, toCase: snakeCase } }
  BARE: substring($A, startChar=1, endChar=-1)
fix: $F.$NAME()";
    assert_eq!(fixed(rule, "f('maxIter')\n"), "f.max_iter()\n");
}

#[test]
fn a_rewriter_reads_the_metavariables_of_its_rule() {
    let rule = r"
rule: { pattern: $F($$$ARGS) }
rewriters:
- id: keyword
  rule: { kind: keyword_argument, has: { field: name, pattern: $K }, all: [{ has: { field: value, pattern: $V } }] }
  fix: '$F.$K: $V'
transform:
  PAIRS: { rewrite: { source: $$$ARGS, rewriters: [keyword], joinBy: ' | ' } }
  TEXT: { rewrite: { source: $$$ARGS, rewriters: [keyword] } }
fix: '{$PAIRS; $TEXT}'";
    let expected = "{f.a: 1 | f.b: 2; x, f.a: 1, f.b: 2}\n";
    assert_eq!(fixed(rule, "f(x, a=1, b=2)\n"), expected);
}

/// The metavariable keeps the last of the equal nodes, as in ast-grep.
#[test]
fn a_repeated_metavariable_holds_equal_code() {
    let rule = "rule: { pattern: $A == $A }";
    let source = "x == x\nx == y\nf(1) == f( 1 )\n";
    let expected = ["x == x A=x", "f(1) == f( 1 ) A=f( 1 )"];
    assert_eq!(matches(rule, "", source), expected);
}

#[test]
fn a_failed_branch_gives_its_metavariables_back() {
    let rule = "rule: { any: [{ all: [{ pattern: f($A) }, { has: { kind: list } }] }, { pattern: f($B) }] }";
    assert_eq!(matches(rule, "", "f(1)\n"), ["f(1) B=1"]);
}

#[test]
fn a_constraint_reads_the_metavariable() {
    let rule = "rule: { pattern: $F($$$ARGS) }\nconstraints: { F: { regex: '^(load|read)$' } }";
    let source = "load(a, b)\nsave(a)\nread()\n";
    let expected = ["load(a, b) F=load ARGS=a, b", "read() F=read"];
    assert_eq!(matches(rule, "", source), expected);
}

#[test]
fn a_project_utility_keeps_its_metavariables() {
    let local = "rule: { all: [{ pattern: $A.fit() }, { matches: name }] }\nutils: { name: { pattern: $B.fit() } }";
    assert_eq!(matches(local, "", "m.fit()\n"), ["m.fit() A=m B=m"]);
    let global = "rule: { all: [{ pattern: $A.fit() }, { matches: name }] }";
    let utility = "id: name\nlanguage: python\nrule: { pattern: $B.fit() }";
    assert_eq!(matches(global, utility, "m.fit()\n"), ["m.fit() A=m"]);
}

#[test]
fn an_argument_of_a_utility_reads_and_binds_the_rule() {
    let utility = "id: wraps\nlanguage: python\narguments: [INNER]\nrule: { kind: call, has: { field: arguments, has: { matches: INNER } } }";
    let rule = "rule: { all: [{ pattern: $F($$$) }, { matches: { wraps: { INNER: { pattern: $V + 1 } } } }] }";
    let source = "f(x + 1)\nf(x + 2)\n";
    assert_eq!(matches(rule, utility, source), ["f(x + 1) F=f V=x"]);
}

#[test]
fn relations_stop_where_they_should() {
    let source = "def f():\n    for a in b:\n        g()\nh()\n";
    let near = "rule: { pattern: $F(), inside: { kind: for_statement } }";
    assert!(matches(near, "", source).is_empty());
    let far = "rule: { pattern: $F(), inside: { kind: for_statement, stopBy: end } }";
    assert_eq!(matches(far, "", source), ["g() F=g"]);
    let child = "rule: { kind: integer, nthChild: 2 }";
    assert_eq!(matches(child, "", "f(1, 2, 3)\n"), ["2"]);
}

struct BareExcept;

impl Rule for BareExcept {
    fn id(&self) -> &'static str {
        "test/bare-except"
    }
}

impl NativeRule for BareExcept {
    fn kinds(&self) -> &[SynKind] {
        &[SynKind::ExceptClause]
    }

    fn check(&self, node: u32, view: &SyntaxView, source: &str) -> bool {
        view.text(node, source).starts_with("except:")
    }
}

#[test]
fn a_rust_rule_runs_in_the_same_pass() {
    let source = "try:\n    a\nexcept:\n    b\ntry:\n    a\nexcept E:\n    b\n";
    let linter = Linter::new(Compiler::default().finish().0);
    let packs = linter.packs(|_| true);
    let view = SyntaxView::parse(source);
    let rules: [&dyn NativeRule; 1] = [&BareExcept];
    let scratch = &mut Scratch::default();
    let (matches, found, stats) = linter.scan_with(&view, source, &packs, &rules, scratch);
    let [NativeMatch { rule: 0, node }] = found[..] else {
        panic!("one bare except: {found:?}");
    };
    assert_eq!(view.node(node).kind, SynKind::ExceptClause);
    assert_eq!((matches.len(), stats.candidates_tried), (0, 0));
}

#[test]
fn dispatch_prefilters_stay_sound_on_strings_floats_and_spaced_attributes() {
    let csv = "rule: { kind: assignment, has: { field: right, stopBy: end, regex: '\\.csv$' } }";
    assert_eq!(
        matches(csv, "", "path = \"data.csv\"\n"),
        ["path = \"data.csv\""]
    );

    let float = "rule: { kind: float, regex: '\\.0$' }";
    assert_eq!(matches(float, "", "num = 1.0\n"), ["1.0"]);

    let exp_float = "rule: { kind: float, regex: '\\.e5$' }";
    assert_eq!(matches(exp_float, "", "num = 1.e5\n"), ["1.e5"]);

    let imag = "rule: { kind: float, regex: '\\.j$' }";
    assert_eq!(matches(imag, "", "num = 1.j\n"), ["1.j"]);

    let fmt_spec =
        "rule: { kind: interpolation, has: { field: format_specifier, regex: '\\.foo$' } }";
    assert_eq!(matches(fmt_spec, "", "s = f\"{x:.foo}\"\n"), ["{x:.foo}"]);

    let spaced = "rule: { kind: attribute, regex: '^x \\. y$' }";
    assert_eq!(matches(spaced, "", "x . y\n"), ["x . y"]);

    let block_comment = "rule: { kind: block, regex: '\\.foo$' }";
    assert_eq!(
        matches(block_comment, "", "def f():\n    x = 1  # data.foo\n"),
        ["x = 1  # data.foo"]
    );

    let body_comment =
        "rule: { kind: function_definition, has: { field: body, regex: '\\.foo$' } }";
    assert_eq!(
        matches(body_comment, "", "def f():\n    x = 1  # data.foo\n"),
        ["def f():\n    x = 1  # data.foo"]
    );

    let decorator_comment = "rule: { kind: decorator, regex: '\\.foo$' }";
    assert_eq!(
        matches(
            decorator_comment,
            "",
            "@dec  # data.foo\ndef f():\n    pass\n"
        ),
        ["@dec  # data.foo"]
    );

    let module_comment = "rule: { kind: module, regex: '\\.foo$' }";
    assert_eq!(
        matches(module_comment, "", "x = 1  # data.foo"),
        ["x = 1  # data.foo"]
    );
}
