use super::{file_forms, inline_copies};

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
