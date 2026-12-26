use std::collections::BTreeMap;

use super::symbol_rules;
use crate::index::CallableKind;

/// One row: a symbol path, its kind, a rule, and whether `find` may show the rule beside it.
type Row = (&'static str, CallableKind, &'static str, bool);

/// `find(exact)` shows a rule beside a symbol only when the rule's pattern or regex resolves to
/// that path, never through a shared last segment or replacement text (dynd/xpd#115).
/// `deprecated-in-scipy` targets the private `scipy.optimize.zeros` module, not the public
/// functions; `removed-in-scipy` targets the removed `scipy.derivative` and only names
/// `scipy.differentiate.derivative` in its replacement text; `removed-in-numpy-2` targets the
/// `ndarray.ptp` method, not the `np.ptp` function.
const ROWS: &[Row] = &[
    (
        "scipy.optimize.brentq",
        CallableKind::Function,
        "deprecated-in-scipy",
        false,
    ),
    (
        "scipy.optimize.bisect",
        CallableKind::Function,
        "deprecated-in-scipy",
        false,
    ),
    (
        "scipy.optimize.zeros.brentq",
        CallableKind::Function,
        "deprecated-in-scipy",
        true,
    ),
    (
        "scipy.optimize.zeros.bisect",
        CallableKind::Function,
        "deprecated-in-scipy",
        true,
    ),
    (
        "scipy.differentiate.derivative",
        CallableKind::Function,
        "removed-in-scipy",
        false,
    ),
    (
        "scipy.derivative",
        CallableKind::Function,
        "removed-in-scipy",
        true,
    ),
    (
        "numpy.ptp",
        CallableKind::Function,
        "removed-in-numpy-2",
        false,
    ),
    (
        "numpy.ndarray.ptp",
        CallableKind::Method,
        "removed-in-numpy-2",
        true,
    ),
];

#[test]
fn symbol_rule_links_boundary_table() {
    let mut cache = BTreeMap::new();
    for &(path, callable, rule, linked) in ROWS {
        let module = path.split('.').next().unwrap_or(path);
        let rules = cache
            .entry(module)
            .or_insert_with(|| {
                symbol_rules(module)
                    .unwrap_or_else(|error| panic!("{module} pack loads: {error:#}"))
            })
            .rules_for(path, Some(callable));
        let id = format!("{module}/{rule}");
        assert_eq!(
            rules.contains(&id),
            linked,
            "{path} ({callable:?}) linked to {id}: expected {linked}, got rules {rules:?}"
        );
    }
}
