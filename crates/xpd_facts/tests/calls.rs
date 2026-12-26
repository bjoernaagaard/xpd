//! What a call does to the program around it.

use std::ops::Range;

use xpd_facts::calls::{CallEffect, CallEffects};
use xpd_python::{SynKind, SyntaxView};

/// What [`CallEffects`] says about one call.
struct Said {
    effect: CallEffect,
    reads: Vec<String>,
    mutated: Vec<String>,
    returns_fresh: bool,
    definition: Option<Range<usize>>,
}

/// Asks about the last call of `source` that is written `call`.
fn ask(source: &str, call: &str) -> Said {
    let sorted = |mut names: Vec<&str>| {
        names.sort_unstable();
        names.into_iter().map(str::to_owned).collect()
    };
    let view = SyntaxView::parse(source);
    let effects = CallEffects::of(view.root(source));
    let start = source.rfind(call).expect("the source holds the call");
    let node = effects
        .root()
        .find(SynKind::Call, &(start..start + call.len()))
        .expect("the text is a call");
    Said {
        effect: effects.call(node),
        reads: sorted(effects.reads(node).into_iter().collect()),
        mutated: sorted(effects.mutated_arg_names(node)),
        returns_fresh: effects.returns_fresh(node),
        definition: effects.local_definition(node),
    }
}

#[test]
fn a_call_is_as_pure_as_its_least_pure_part() {
    for (source, call, expected) in [
        (
            "import numpy as np\nnp.exp(x)\n",
            "np.exp(x)",
            CallEffect::Pure,
        ),
        (
            "import math\nmath.sqrt(x)\n",
            "math.sqrt(x)",
            CallEffect::Pure,
        ),
        ("sum(x)\n", "sum(x)", CallEffect::Pure),
        ("load(x)\n", "load(x)", CallEffect::Unknown),
        ("sum(load(x))\n", "sum(load(x))", CallEffect::Unknown),
        ("sum(y := x)\n", "sum(y := x)", CallEffect::Effectful),
        ("sum(rng)\n", "sum(rng)", CallEffect::Effectful),
        ("with sum(x): ...\n", "sum(x)", CallEffect::Effectful),
        ("def f(sum):\n    sum(x)\n", "sum(x)", CallEffect::Unknown),
    ] {
        assert_eq!(ask(source, call).effect, expected, "{source}");
    }
}

#[test]
fn a_function_of_the_file_does_what_its_body_does() {
    for (body, expected) in [
        ("return x + 1", CallEffect::Pure),
        ("y = [x]\n    y[0] = 1\n    return y", CallEffect::Pure),
        ("x[0] = 1", CallEffect::Effectful),
        ("global z\n    z = x", CallEffect::Effectful),
        ("return load(x)", CallEffect::Unknown),
        ("return f(x)", CallEffect::Unknown),
    ] {
        let source = format!("def f(x):\n    {body}\n\n\nf(a)\n");
        assert_eq!(ask(&source, "f(a)").effect, expected, "{source}");
    }
}

#[test]
fn a_call_reads_what_the_function_takes_from_around_it() {
    let source = "def g():\n    return z\n\n\ndef f(x):\n    return x + y + g()\n\n\nf(a.b, c=d)\n";
    let said = ask(source, "f(a.b, c=d)");
    assert_eq!(said.reads, ["a", "d", "f", "g", "y", "z"]);
    assert!(source[said.definition.unwrap()].starts_with("def f"));
}

#[test]
fn a_call_changes_the_arguments_that_the_body_changes() {
    for (source, changed) in [
        (
            "def f(x, y):\n    x[0] = 1\n    return y\n\n\nf(a, y=b)\n",
            vec!["a"],
        ),
        ("def f(x, y):\n    y.append(1)\n\n\nf(a, y=b)\n", vec!["b"]),
        ("def f(x, y):\n    return x\n\n\nf(a, y=b)\n", vec![]),
        ("f(a, y=b)\n", vec!["a", "b"]),
        ("c = f(a, y=b)\n", vec![]),
    ] {
        let found = ask(source, "f(a, y=b)").mutated;
        assert_eq!(found, changed, "{source}");
    }
}

#[test]
fn a_factory_gives_each_caller_its_own_object() {
    for (body, fresh) in [
        ("return []", true),
        ("y = {}\n    return y", true),
        ("return Model(x)", true),
        ("return g()", true),
        ("return x", false),
        ("if x:\n        return []\n    return x", false),
    ] {
        let source = format!("def g():\n    return []\n\n\ndef f(x):\n    {body}\n\n\nf(a)\n");
        let found = ask(&source, "f(a)").returns_fresh;
        assert_eq!(found, fresh, "{source}");
    }
}
