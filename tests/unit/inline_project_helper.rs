use super::{file_forms, inline_copies, inline_copy_edit};

const HELPERS: &str = "import numpy as np\n\n\ndef integer_scalar(value: object) -> bool:\n    \"\"\"Doc.\"\"\"\n    return isinstance(value, (int, np.integer)) and not isinstance(value, bool)\n\n\n\ndef capacity_ok(b0, bn, capacity):\n    return bn <= capacity and b0 >= -capacity\n";

/// One row: a label, the code of a second module, and the suggestion `inline-project-helper`
/// gives for it, or `None` when it stays quiet.
type Row = (&'static str, &'static str, Option<&'static str>);

/// A test spells out `integer_scalar` when it equals the helper's body or its negation after
/// De Morgan, operand reordering and renaming, as a whole or as part of a longer chain
/// (dynd/xpd#113). Other type tuples, a hole bound to two different names, another one-return
/// function whose whole body is the copy, single-operand tests, and helpers such as
/// `capacity_ok` built only from parameters and operators stay quiet.
const ROWS: &[Row] = &[
    (
        "negated copy",
        "def f(rows):\n    if isinstance(rows, bool) or not isinstance(rows, (int, np.integer)):\n        raise TypeError\n",
        Some("`not integer_scalar(rows)`"),
    ),
    (
        "negated copy with an extra disjunct",
        "def f(n):\n    if isinstance(n, bool) or not isinstance(n, (int, np.integer)) or n < 1:\n        raise ValueError\n",
        Some("`not integer_scalar(n) or n < 1`"),
    ),
    (
        "positive copy, operands swapped, attribute argument",
        "def f(self):\n    return not isinstance(self.k, bool) and isinstance(self.k, (int, np.integer)) and self.k > 0\n",
        Some("`integer_scalar(self.k) and self.k > 0`"),
    ),
    (
        "parenthesized negation",
        "def f(x):\n    assert not (isinstance(x, (int, np.integer)) and not isinstance(x, bool))\n",
        Some("`not integer_scalar(x)`"),
    ),
    (
        "other type tuple",
        "def f(x):\n    if isinstance(x, bool) or not isinstance(x, int):\n        raise TypeError\n",
        None,
    ),
    (
        "hole bound to two names",
        "def f(x, y):\n    if isinstance(x, bool) or not isinstance(y, (int, np.integer)):\n        raise TypeError\n",
        None,
    ),
    (
        "whole body of another one-return function",
        "def is_nonbool_int(val):\n    return isinstance(val, (int, np.integer)) and not isinstance(val, bool)\n",
        None,
    ),
    (
        "helper of parameters and operators only",
        "def f(lo, hi, cap):\n    if hi <= cap and lo >= -cap:\n        return True\n",
        None,
    ),
    (
        "one operand",
        "def f(x):\n    if not isinstance(x, (int, np.integer)):\n        raise TypeError\n",
        None,
    ),
];

#[test]
fn inline_project_helper_boundary_table() {
    let helpers = file_forms(&crate::syntax::parse(HELPERS).root());
    for &(label, code, expected) in ROWS {
        let site = file_forms(&crate::syntax::parse(code).root());
        let files = [
            ("pkg/_checks.py", Some("pkg._checks"), &helpers),
            ("pkg/user.py", Some("pkg.user"), &site),
        ];
        let copies = inline_copies(&files);
        let found = copies
            .iter()
            .find(|c| c.path == "pkg/user.py")
            .map(|c| c.message.clone());
        match expected {
            Some(call) => assert!(
                found.as_deref().is_some_and(|m| m.contains(call)),
                "{label}: {found:?}"
            ),
            None => assert!(found.is_none(), "{label}: {found:?}"),
        }
    }
}

const VALIDATORS: &str = "import numpy as np\n\n\ndef finite_real_array(values, message):\n    raw = np.asarray(values)\n    if raw.dtype.kind not in \"iuf\" or not np.isfinite(raw).all():\n        raise ValueError(message)\n    return np.asarray(raw, dtype=np.float64)\n\n\ndef nonempty_finite_real_array(values, label):\n    \"\"\"Doc.\"\"\"\n    message = f\"{label} must be nonempty\"\n    array = finite_real_array(values, message)\n    if not array.size:\n        raise ValueError(message)\n    return array\n";

/// A function repeats a `preferred-helpers` validator when the raise guards it applies to one
/// parameter, following conversions and calls, include every guard of the helper (dynd/xpd#121).
/// A missing guard, guards split over two parameters, a test that returns instead of raising, a
/// function that already calls the helper, and the callers of a reported copy stay quiet.
const VALIDATOR_ROWS: &[Row] = &[
    (
        "inline copy after asarray",
        "def risk_array(values):\n    array = np.asarray(values)\n    if array.dtype.kind not in \"iuf\":\n        raise ValueError\n    if not array.size or not np.isfinite(array).all():\n        msg = \"bad\"\n        raise ValueError(msg)\n    return array\n",
        Some("`nonempty_finite_real_array(values, ...)`"),
    ),
    (
        "helper's callee plus the missing guard",
        "def impact(data, ndim):\n    array = finite_real_array(data, \"bad\")\n    if array.ndim != ndim or array.size == 0:\n        raise ValueError\n    return array\n",
        Some("`nonempty_finite_real_array(data, ...)`"),
    ),
    (
        "np.all and a size comparison",
        "def check(x):\n    try:\n        a = np.asarray(x)\n    except TypeError as e:\n        raise ValueError from e\n    if a.size == 0 or a.dtype.kind not in \"iuf\" or not np.all(np.isfinite(a)):\n        raise ValueError\n",
        Some("`nonempty_finite_real_array(x, ...)`"),
    ),
    (
        "method",
        "class Model:\n    def fit(self, y):\n        y = np.asarray(y)\n        if not y.size or y.dtype.kind not in \"iuf\" or not np.isfinite(y).all():\n            raise ValueError\n        return self\n",
        Some("`Model.fit` checks `y`"),
    ),
    (
        "missing the size guard",
        "def check(x):\n    a = np.asarray(x)\n    if a.dtype.kind not in \"iuf\" or not np.isfinite(a).all():\n        raise ValueError\n",
        None,
    ),
    (
        "guards split over two parameters",
        "def check(x, y):\n    a = np.asarray(x)\n    b = np.asarray(y)\n    if a.dtype.kind not in \"iuf\" or not b.size or not np.isfinite(a).all():\n        raise ValueError\n",
        None,
    ),
    (
        "test returns instead of raising",
        "def check(x):\n    a = np.asarray(x)\n    if not a.size or a.dtype.kind not in \"iuf\" or not np.isfinite(a).all():\n        return None\n    return a\n",
        None,
    ),
    (
        "already calls the helper",
        "def check(x):\n    a = nonempty_finite_real_array(x, \"x\")\n    if a.ndim != 1:\n        raise ValueError\n    return a\n",
        None,
    ),
    (
        "caller of a reported copy",
        "def local_copy(v):\n    a = np.asarray(v)\n    if not a.size or a.dtype.kind not in \"iuf\" or not np.isfinite(a).all():\n        raise ValueError\n    return a\n\n\ndef caller(prices):\n    p = local_copy(prices)\n    if p.ndim != 1:\n        raise ValueError\n    return p\n",
        Some("`local_copy` checks `v`"),
    ),
];

#[test]
fn preferred_helper_boundary_table() {
    let helpers = file_forms(&crate::syntax::parse(VALIDATORS).root());
    let preferred = ["pkg._arrays.nonempty_finite_real_array".to_owned()];
    for &(label, code, expected) in VALIDATOR_ROWS {
        let site = file_forms(&crate::syntax::parse(code).root());
        let files = [
            (
                "pkg/_arrays.py",
                Some("pkg._arrays"),
                helpers.validators.as_slice(),
            ),
            ("pkg/user.py", Some("pkg.user"), site.validators.as_slice()),
        ];
        let copies = super::super::validators::validator_copies(&files, &preferred);
        let messages: Vec<&str> = copies.iter().map(|c| c.message.as_str()).collect();
        assert!(
            copies.iter().all(|c| c.path == "pkg/user.py"),
            "{label}: the helper module reports itself: {messages:?}"
        );
        match expected {
            Some(text) => assert!(
                messages.len() == 1 && messages[0].contains(text),
                "{label}: {messages:?}"
            ),
            None => assert!(messages.is_empty(), "{label}: {messages:?}"),
        }
        let unlisted = super::super::validators::validator_copies(&files, &[]);
        assert!(
            unlisted.is_empty(),
            "{label}: reports without preferred-helpers"
        );
    }
}

#[test]
fn preferred_helper_ignores_external_and_method_callees() {
    let helpers = file_forms(&crate::syntax::parse(VALIDATORS).root());
    let unrelated_module = file_forms(
        &crate::syntax::parse(
            "import numpy as np\n\n\ndef validate(values):\n    raw = np.asarray(values)\n    if raw.dtype.kind not in \"iuf\" or not np.isfinite(raw).all():\n        raise ValueError\n    return raw\n",
        )
        .root(),
    );
    let preferred = ["pkg._arrays.nonempty_finite_real_array".to_owned()];

    let cases: &[(&str, &str, Option<&str>)] = &[
        (
            "external module attribute call does not borrow project validate",
            "import ext\n\n\ndef check(x):\n    a = ext.validate(x)\n    if not a.size:\n        raise ValueError\n    return a\n",
            None,
        ),
        (
            "external from-import does not borrow project validate",
            "from ext import validate\n\n\ndef check(x):\n    a = validate(x)\n    if not a.size:\n        raise ValueError\n    return a\n",
            None,
        ),
        (
            "method call self.validate does not borrow project validate",
            "class Runner:\n    def check(self, x):\n        a = self.validate(x)\n        if not a.size:\n            raise ValueError\n        return a\n",
            None,
        ),
        (
            "object method call obj.validate does not borrow project validate",
            "def check(obj, x):\n    a = obj.validate(x)\n    if not a.size:\n        raise ValueError\n    return a\n",
            None,
        ),
        (
            "external star import does not borrow project validate",
            "from ext import *\n\n\ndef check(x):\n    a = validate(x)\n    if not a.size:\n        raise ValueError\n    return a\n",
            None,
        ),
        (
            "parameter shadowing does not borrow project validate",
            "def check(x, validate):\n    a = validate(x)\n    if not a.size:\n        raise ValueError\n    return a\n",
            None,
        ),
        (
            "explicitly imported project helper resolves across modules",
            "from pkg._arrays import finite_real_array as fra\n\n\ndef impact(data):\n    array = fra(data, \"bad\")\n    if array.size == 0:\n        raise ValueError\n    return array\n",
            Some("`nonempty_finite_real_array(data, ...)`"),
        ),
        (
            "qualified imported project module resolves across modules",
            "from pkg import _arrays as arr\n\n\ndef impact(data):\n    array = arr.finite_real_array(data, \"bad\")\n    if array.size == 0:\n        raise ValueError\n    return array\n",
            Some("`nonempty_finite_real_array(data, ...)`"),
        ),
        (
            "relative import resolves across modules",
            "from ._arrays import finite_real_array\n\n\ndef impact(data):\n    array = finite_real_array(data, \"bad\")\n    if array.size == 0:\n        raise ValueError\n    return array\n",
            Some("`nonempty_finite_real_array(data, ...)`"),
        ),
    ];

    for &(label, code, expected) in cases {
        let site = file_forms(&crate::syntax::parse(code).root());
        let files = [
            (
                "pkg/_arrays.py",
                Some("pkg._arrays"),
                helpers.validators.as_slice(),
            ),
            (
                "pkg/other.py",
                Some("pkg.other"),
                unrelated_module.validators.as_slice(),
            ),
            ("pkg/user.py", Some("pkg.user"), site.validators.as_slice()),
        ];
        let copies = super::super::validators::validator_copies(&files, &preferred);
        let messages: Vec<&str> = copies.iter().map(|c| c.message.as_str()).collect();
        match expected {
            Some(text) => assert!(
                messages.len() == 1 && messages[0].contains(text),
                "{label}: {messages:?}"
            ),
            None => assert!(messages.is_empty(), "{label}: {messages:?}"),
        }
    }
}

/// One row: a label, the code of a second module, the 1-based line of the reported site, and
/// the text `inline_copy_edit` writes over the site, or `None` when it leaves the site alone.
type EditRow = (&'static str, &'static str, usize, Option<&'static str>);

/// The executable fix replaces the whole maximal condition with the suggestion and keeps the
/// operands the helper does not cover (dynd/xpd#124). A condition holding a comment, the body
/// of another one-return helper, a line without a copy, and a helper the other module does not
/// define get no edit.
const EDIT_ROWS: &[EditRow] = &[
    (
        "negated copy with an extra disjunct",
        "def f(n):\n    if isinstance(n, bool) or not isinstance(n, (int, np.integer)) or n < 1:\n        raise ValueError\n",
        2,
        Some("not integer_scalar(n) or n < 1"),
    ),
    (
        "whole positive copy",
        "def f(x):\n    ok = isinstance(x, (int, np.integer)) and not isinstance(x, bool)\n    return ok\n",
        2,
        Some("integer_scalar(x)"),
    ),
    (
        "comment inside the condition",
        "def f(x):\n    ok = (\n        isinstance(x, (int, np.integer))  # numbers\n        and not isinstance(x, bool)\n    )\n    return ok\n",
        3,
        None,
    ),
    (
        "body of another one-return helper",
        "def positive(x):\n    return isinstance(x, (int, np.integer)) and not isinstance(x, bool) and x > 0\n",
        2,
        None,
    ),
    (
        "parenthesized body of another one-return helper",
        "def positive(x):\n    return (\n        isinstance(x, (int, np.integer)) and not isinstance(x, bool) and x > 0\n    )\n",
        3,
        None,
    ),
    (
        "other line",
        "def f(n):\n    if isinstance(n, bool) or not isinstance(n, (int, np.integer)) or n < 1:\n        raise ValueError\n",
        1,
        None,
    ),
];

#[test]
fn inline_copy_edit_boundary_table() {
    let helpers = crate::syntax::parse(HELPERS);
    for &(label, code, line, expected) in EDIT_ROWS {
        let site = crate::syntax::parse(code);
        let edit = inline_copy_edit(&site.root(), line, &helpers.root(), "integer_scalar");
        assert_eq!(
            edit.as_ref().map(|(_, text)| text.as_str()),
            expected,
            "{label}"
        );
        if let Some((range, _)) = edit {
            assert!(
                site.source()[range].contains("isinstance"),
                "{label}: range covers the condition"
            );
        }
    }
    let site = crate::syntax::parse(EDIT_ROWS[0].1);
    assert!(
        inline_copy_edit(&site.root(), 2, &helpers.root(), "capacity_ok").is_none(),
        "helper that the site does not copy"
    );
}
