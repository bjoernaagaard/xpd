use super::{file_expressions, inline_expressions};

/// Formulas shaped like the scikit-com sites of dynd/xpd#119: coercions, guards and locals
/// before the return, a tuple unpack of `np.broadcast_arrays`, and an operator-only formula.
const FORMULAS: &str = r#"import numpy as np


def capture_price(price, generation):
    """Doc."""
    p = np.asarray(price, dtype=np.float64)
    q = np.asarray(generation, dtype=np.float64)
    total_q = np.sum(q).item()
    if total_q <= 0.0:
        return 0.0
    return (np.vdot(p, q) / total_q).item()


def minram_sfd(ram_sfd, r_amr, f_max_sfd):
    return np.maximum(
        np.asarray(ram_sfd, dtype=np.float64),
        r_amr * np.asarray(f_max_sfd, dtype=np.float64),
    )


def residual_load(load, wind, solar):
    demand, wind_arr, solar_arr = np.broadcast_arrays(
        finite_float_array(load, "load"),
        finite_float_array(wind, "wind"),
        finite_float_array(solar, "solar"),
    )
    return demand - wind_arr - solar_arr


def lp_equality_constraint(a_eq, x, b_eq):
    aex = np.asarray(a_eq @ x, dtype=np.float64)
    return aex - b_eq
"#;

/// One row: a label, the module of the second file (`pkg.formulas` appends the code to the
/// formulas file), its code, and a text the finding there contains, or `None` when the rule
/// stays quiet on that file.
type Row = (
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
);

/// A site recomputes a formula when it equals it, or contains all terms of its sum or product,
/// after coercions, `.item()`, validators and once-assigned locals unfold, reductions meet their
/// method form, and sums, products and `np.maximum` arguments reorder (dynd/xpd#119). Two
/// formula functions with the same formula are one pair. A pair naming one operation, another
/// package, a two-operation
/// formula from another subpackage, two parameters bound to one expression, another reduction,
/// an operator-only formula under other names, plain clones, one-operation formulas and a
/// function's own body stay quiet.
const ROWS: &[Row] = &[
    (
        "capture price inside a longer quotient (value_factor)",
        "pkg.user",
        "def value_factor(prices, generation, *, zero_tol=1e-12):\n    p_arr = np.asarray(prices, dtype=np.float64)\n    g_arr = np.asarray(generation, dtype=np.float64)\n    total_gen = np.sum(g_arr).item()\n    mean_price = np.mean(p_arr).item()\n    if total_gen <= 0.0:\n        raise ValueError\n    capture = np.vdot(p_arr, g_arr).item() / total_gen\n    return capture / mean_price\n",
        Some("Call `capture_price(prices, generation)`"),
    ),
    (
        "method-form reduction and validators (capture_ratio)",
        "pkg.user",
        "def capture_ratio(prices, generation):\n    price = finite_float_array(prices, \"prices\")\n    gen = finite_float_array(generation, \"generation\")\n    total_gen = float(gen.sum())\n    capture = np.vdot(price, gen) / total_gen\n    return (capture / price.mean(), True)\n",
        Some("Call `capture_price(prices, generation)`"),
    ),
    (
        "commuted maximum around another call (ram_with_minram)",
        "pkg.user",
        "def ram_with_minram(f_max, frm, fav, f_ref, min_ram):\n    fm = np.asarray(f_max, dtype=np.float64)\n    return np.maximum(min_ram * fm, ram_from_reference(fm, frm, fav, f_ref))\n",
        Some("Call `minram_sfd(ram_from_reference(fm, frm, fav, f_ref), min_ram, f_max)`"),
    ),
    (
        "operator-only formula with the same names (residual_load_error)",
        "pkg.user",
        "def residual_load_error(load, wind, solar, forecast_residual):\n    return np.asarray(\n        np.asarray(load, dtype=np.float64)\n        - np.asarray(wind, dtype=np.float64)\n        - np.asarray(solar, dtype=np.float64)\n        - np.asarray(forecast_residual, dtype=np.float64),\n        dtype=np.float64,\n    )\n",
        Some("`residual_load` from `pkg.formulas` as part of a longer sum or product"),
    ),
    (
        "pair across a no-op coercion (lp_constraint_slack)",
        "pkg.formulas",
        "\n\ndef lp_constraint_slack(a_mat, x, b_vec):\n    return a_mat @ x - b_vec\n",
        Some("`lp_equality_constraint` in `pkg.formulas` and `lp_constraint_slack`"),
    ),
    (
        "pair with one named operation",
        "pkg.user",
        "def dot_return(scale, sigmas, dw):\n    return float(scale * np.vdot(sigmas, dw))\n\n\ndef dot_item(scale, sigmas, dw):\n    return scale * np.vdot(sigmas, dw).item()\n",
        None,
    ),
    (
        "operator-only formula under other names",
        "pkg.user",
        "def spread(a, b, c, d):\n    return a - b - c - d\n",
        None,
    ),
    (
        "operator-only pair across modules",
        "pkg.user",
        "def slack(a_mat, x, b_vec):\n    return a_mat @ x - b_vec\n",
        None,
    ),
    (
        "another top-level package",
        "other.user",
        "def ratio(prices, generation):\n    return np.vdot(prices, generation) / np.sum(generation) / np.mean(prices)\n",
        None,
    ),
    (
        "two-operation formula from another subpackage",
        "pkg.sub.user",
        "def ratio(prices, generation):\n    return np.vdot(prices, generation) / np.sum(generation) / np.mean(prices)\n",
        None,
    ),
    (
        "two parameters bound to one name",
        "pkg.user",
        "def self_weighted(x):\n    return np.vdot(x, x) / np.sum(x)\n",
        None,
    ),
    (
        "another reduction",
        "pkg.user",
        "def ratio(prices, generation):\n    return np.vdot(prices, generation) / np.mean(generation)\n",
        None,
    ),
    (
        "plain alpha-renamed clones left to duplicate-definition",
        "pkg.user",
        "def scaled_gap(a, b, c):\n    return np.exp(a) * (b - c)\n\n\ndef scaled_diff(x, y, z):\n    return np.exp(x) * (y - z)\n",
        None,
    ),
    (
        "one-operation formula",
        "pkg.user",
        "def project(x, y):\n    return np.dot(x, y)\n\n\ndef g(x, y):\n    return np.dot(x, y)[0]\n",
        None,
    ),
    (
        "own body",
        "pkg.user",
        "def total_cost(price, qty):\n    cost = np.sum(price * qty)\n    return cost * 1.2\n",
        None,
    ),
];

#[test]
fn inline_exported_expression_boundary_table() {
    for &(label, module, code, expected) in ROWS {
        let (site_path, formulas_code, site_code) = if module == "pkg.formulas" {
            (
                "pkg/formulas.py",
                format!("{FORMULAS}{code}"),
                String::new(),
            )
        } else {
            (
                match module {
                    "pkg.user" => "pkg/user.py",
                    "pkg.sub.user" => "pkg/sub/user.py",
                    _ => "other/user.py",
                },
                FORMULAS.to_owned(),
                format!("import numpy as np\n\n\n{code}"),
            )
        };
        let formulas = file_expressions(&crate::syntax::parse(&formulas_code).root());
        let site = file_expressions(&crate::syntax::parse(&site_code).root());
        let files = [
            ("pkg/formulas.py", Some("pkg.formulas"), &formulas),
            (site_path, Some(module), &site),
        ];
        let found: Vec<String> = inline_expressions(&files)
            .into_iter()
            .filter(|f| f.places.iter().any(|(path, _)| path == site_path))
            .map(|f| f.message)
            .collect();
        match expected {
            Some(text) => assert!(
                found.len() == 1 && found[0].contains(text),
                "{label}: {found:?}"
            ),
            None => assert!(found.is_empty(), "{label}: {found:?}"),
        }
    }
}
