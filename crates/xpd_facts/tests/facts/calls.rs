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
        (
            "def f(math):\n    math.next_value(x)\n\ndef g():\n    import math\n",
            "math.next_value(x)",
            CallEffect::Unknown,
        ),
        (
            "import math\ndef f(math):\n    math.sqrt(x)\n",
            "math.sqrt(x)",
            CallEffect::Unknown,
        ),
        (
            "def f():\n    import math\n    math.sqrt(x)\n",
            "math.sqrt(x)",
            CallEffect::Pure,
        ),
        ("[sum(x) for sum in y]\n", "sum(x)", CallEffect::Unknown),
        (
            "def f():\n    sum(x)\n    [sum for sum in y]\n",
            "sum(x)",
            CallEffect::Pure,
        ),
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
        ("y = own()\n    y[0] = 1", CallEffect::Pure),
        ("y = shared()\n    y[0] = 1", CallEffect::Effectful),
        ("y = max(x)\n    y[0] = 1", CallEffect::Effectful),
        (
            "y = []\n    for y in x:\n        y[0] = 1",
            CallEffect::Effectful,
        ),
        ("y = []\n    y, z = x\n    y[0] = 1", CallEffect::Effectful),
        (
            "y = []\n    if y := x:\n        y[0] = 1",
            CallEffect::Effectful,
        ),
        ("y = []\n    y += [1]\n    y[0] = 1", CallEffect::Pure),
    ] {
        let source = format!(
            "def own():\n    return []\n\ndef shared():\n    return CACHE\n\ndef f(x):\n    {body}\n\n\nf(a)\n"
        );
        assert_eq!(ask(&source, "f(a)").effect, expected, "{source}");
    }
}

#[test]
fn a_call_reads_what_the_function_takes_from_around_it() {
    let source = "def g():\n    return z\n\n\ndef f(x):\n    return x + y + g()\n\n\nf(a.b, c=d)\n";
    let said = ask(source, "f(a.b, c=d)");
    assert_eq!(said.reads, ["a", "d", "f", "g", "y", "z"]);
    assert!(source[said.definition.unwrap()].starts_with("def f"));
    for (body, reads) in [
        ("return [y for y in x]", vec!["a", "f"]),
        ("return [y for y in x] + y", vec!["a", "f", "y"]),
        ("return [y for y in y]", vec!["a", "f", "y"]),
        ("return sum(args)", vec!["a", "f", "sum"]),
    ] {
        let source = format!("def f(x, *args: int):\n    {body}\n\n\nf(a)\n");
        assert_eq!(ask(&source, "f(a)").reads, reads, "{source}");
    }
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
    for (source, call, changed) in [
        (
            "def f(a, *args, b=None):\n    b[0] = 1\n\n\nf(x, y, b=z)\n",
            "f(x, y, b=z)",
            vec!["z"],
        ),
        (
            "def f(a, *args: object, b: list = []):\n    b.append(1)\n\n\nf(x, y, b=z)\n",
            "f(x, y, b=z)",
            vec!["z"],
        ),
        (
            "def f(a, *, b):\n    b[0] = 1\n\n\nf(x, b=z)\n",
            "f(x, b=z)",
            vec!["z"],
        ),
        (
            "def f(a, /, **kw):\n    a[0] = 1\n\n\nf(x, a=y)\n",
            "f(x, a=y)",
            vec!["x"],
        ),
        (
            "def f(a, b):\n    b[0] = 1\n\n\nf(x,  # note\n  y)\n",
            "f(x,  # note\n  y)",
            vec!["y"],
        ),
        (
            "def f(a, b, c):\n    c[0] = 1\n\n\nf(x, *y, z)\n",
            "f(x, *y, z)",
            vec!["y", "z"],
        ),
        (
            "def f(a, b):\n    b[0] = 1\n\n\nf(x, **y)\n",
            "f(x, **y)",
            vec!["y"],
        ),
        (
            "def g(b):\n    b[0] = 1\n\n\ndef f(a):\n    g(a)\n\n\nf(x)\n",
            "f(x)",
            vec!["x"],
        ),
    ] {
        let found = ask(source, call).mutated;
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
        ("return [] if x else CACHE", false),
        ("flag = []\n    return CACHE if flag else OTHER", false),
        ("return [] if x else {}", true),
        ("return ([] if x else {}, CACHE)", true),
        ("return ([], CACHE)", true),
        ("return g() if x else stale()", false),
        ("return g() if x else []", true),
        (
            "if x:\n        y = g()\n    else:\n        y = stale()\n    return y",
            false,
        ),
        (
            "if x:\n        y = g()\n    else:\n        y = other_fresh()\n    return y",
            true,
        ),
        ("y = stale()\n    y = g()\n    return y", true),
        ("y = g()\n    y = stale()\n    return y", false),
        ("y = []\n    z = y\n    return z", true),
        ("if x:\n        y = []\n    return y", false),
        (
            "y = []\n    for item in x:\n        if item:\n            y = x\n            break\n    return y",
            false,
        ),
        (
            "y = []\n    for item in x:\n        if item:\n            return y\n        y = x\n        continue\n    return []",
            false,
        ),
        (
            "a = []\n    b = []\n    c = []\n    for _ in x:\n        c = b\n        b = a\n        a = x\n    return c",
            false,
        ),
        (
            "a = []\n    b = []\n    for item in x:\n        if item:\n            return b\n        b = a\n        a = x\n    return []",
            false,
        ),
        (
            "y = []\n    for item in x:\n        y.append(item)\n    return y",
            true,
        ),
        (
            "y = []\n    try:\n        y = x\n        maybe()\n    except Exception:\n        return y\n    return []",
            false,
        ),
    ] {
        let source = format!(
            "def g():\n    return []\n\n\ndef other_fresh():\n    return {{}}\n\n\ndef stale():\n    return CACHE\n\n\ndef f(x):\n    {body}\n\n\nf(a)\n"
        );
        let found = ask(&source, "f(a)").returns_fresh;
        assert_eq!(found, fresh, "{source}");
    }
}
