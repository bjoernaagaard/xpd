//! Matcher regression tests for the python cleanup and defect unit.

use xpd_lint::Scratch;
use xpd_python::SyntaxView;
use xpd_rules::{bundled_linter, document};

fn hits(pack: &str, rule: &str, source: &str) -> Vec<(u32, usize)> {
    let linter = bundled_linter();
    let packs = linter.packs(|name| name == pack);
    let view = SyntaxView::parse(source);
    let mut scratch = Scratch::default();
    let (matches, _) = linter.scan(&view, source, &packs, &mut scratch);
    let program = linter.program();
    matches
        .into_iter()
        .filter_map(|m| {
            let doc = program.document(m.document);
            (doc.rule == rule).then(|| (doc.position, view.line_of(m.start) + 1))
        })
        .collect()
}

#[test]
fn hasattr_probe_ternary_requires_probed_name_to_match_read_attribute() {
    let mismatch = "def read(o):\n    return o.value if hasattr(o, \"legacy\") else o.other\n";
    assert_eq!(hits("python", "hasattr-probe", mismatch), vec![(1, 2)]);

    let matched = "def read(o):\n    return o.tstats if hasattr(o, \"tstats\") else o.tvalues\n";
    assert_eq!(hits("python", "hasattr-probe", matched), vec![(0, 2)]);

    let escaped = "def read(o):\n    return o.value if hasattr(o, \"value\\n\") else o.other\n";
    assert_eq!(hits("python", "hasattr-probe", escaped), vec![(1, 2)]);
}

#[test]
fn symbol_alias_exempts_only_earlier_module_level_value_bindings() {
    let source = "def parse_orders():\n    return 1\n\n\
                  legacy = parse_orders\n\
                  parse_orders = wrap(parse_orders)\n\n\
                  value = 3\n\n\
                  class Widget:\n    def value(self):\n        return 1\n\n    other = value\n\n\
                  df = load_data()\n\
                  result = df\n";
    assert_eq!(
        hits("python", "symbol-alias", source),
        vec![(0, 4), (0, 13)]
    );
}

#[test]
fn parameter_alias_utility_preserves_parameter_name_binding() {
    let source = "def f(a=None, b=None):\n    a = a or b\n    c = 1\n    c = c or b\n\n\
                  def g(a=None, **kw):\n    a = a or kw.pop(\"old\", None)\n    x = None\n    x = x or kw.pop(\"old\", None)\n";
    assert_eq!(
        hits("python", "parameter-alias", source),
        vec![(0, 2), (2, 7)]
    );
}

#[test]
fn pymc_unseeded_sampling_folded_guard_matches_each_case_once() {
    let source = "import pymc as pm\n\n\
                  with pm.Model():\n\
                      pm.sample(draws=10)\n\
                      pm.sample(draws=10, random_seed=None)\n\
                      pm.sample(draws=10, random_seed=-1)\n\
                      pm.sample(draws=10, random_seed=0)\n";
    assert_eq!(
        hits("pymc", "unseeded-sampling", source),
        vec![(0, 4), (1, 5), (2, 6)]
    );
}

#[test]
fn folded_pack_utilities_keep_expected_matches() {
    assert!(document("pymoo", "deprecated-in-pymoo", 3).is_some());
    assert!(document("pymoo", "has-terminated-assignment", 0).is_some());
    assert!(document("quantile_forest", "quantile-out-of-range", 0).is_some());
    assert!(document("quantile_forest", "quantile-out-of-range", 1).is_some());

    let qf = "from quantile_forest import RandomForestQuantileRegressor\n\n\
              reg = RandomForestQuantileRegressor(default_quantiles=-0.1, random_state=0)\n\
              preds = reg.predict(X, quantiles=[10, 50])\n";
    assert_eq!(
        hits("quantile_forest", "quantile-out-of-range", qf),
        vec![(0, 3), (1, 4)]
    );
}
