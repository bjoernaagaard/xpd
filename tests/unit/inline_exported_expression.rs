use std::collections::BTreeSet;

use super::{file_expressions, inline_expression_edit, inline_expressions};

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


def black76_call(forward, strike, volatility, rate, maturity):
    """Discounted futures call option under lognormal dynamics."""
    return lognormal_option(
        forward,
        strike,
        volatility * volatility * maturity,
        "call",
        discount=np.exp(-rate * maturity),
    )


def spot_proxy(average_forward, seasonal_premium):
    """Implied spot proxy."""
    fbar = np.asarray(average_forward, dtype=np.float64)
    prem = np.asarray(seasonal_premium, dtype=np.float64)
    return np.asarray(fbar * np.exp(prem), dtype=np.float64)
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
/// formula functions with the same formula are one pair when the formula names enough distinct
/// operations for their distance. A pair naming one operation, any operator-only pair, another
/// package, a two-operation formula from another subpackage, two parameters bound to one
/// expression, another reduction, an operator-only formula under other names, plain clones,
/// one-named-operation formulas even when wrapped as a whole return (dynd/xpd#132), and a
/// function's own body stay quiet. A hole binds a compound expression only in the formula's
/// subpackage, when the site function shares a name or docstring word with the formula
/// function, or with its parameter names when the site is the whole return of a formula
/// function in the same module, and never a sign flip that normalization makes
/// (dynd/xpd#128).
const ROWS: &[Row] = &[
    (
        "compound forward with a shared name word (black_scholes_call)",
        "pkg.user",
        "def black_scholes_call(spot, volatility, strike, rate, maturity):\n    \"\"\"Black-Scholes call on a geometric Brownian motion.\"\"\"\n    forward = spot * np.exp(rate * maturity)\n    value = lognormal_option(\n        forward, strike, volatility * volatility * maturity, \"call\", discount=np.exp(-rate * maturity)\n    )\n    return np.asarray(value, dtype=np.float64)\n",
        Some(
            "Call `black76_call(spot * np.exp(rate * maturity), strike, volatility, rate, maturity)`",
        ),
    ),
    (
        "compound forward without a shared word",
        "pkg.user",
        "def premium(spot, volatility, strike, rate, maturity):\n    forward = spot * np.exp(rate * maturity)\n    return lognormal_option(\n        forward, strike, volatility * volatility * maturity, \"call\", discount=np.exp(-rate * maturity)\n    )\n",
        None,
    ),
    (
        "one-named-op formula in whole return of a same-module formula (cost_of_carry_forward)",
        "pkg.formulas",
        "\n\ndef cost_of_carry_forward(spot, rate, convenience_yield, maturity):\n    \"\"\"Cost-of-carry forward.\"\"\"\n    s = np.asarray(spot, dtype=np.float64)\n    r = np.asarray(rate, dtype=np.float64)\n    y = np.asarray(convenience_yield, dtype=np.float64)\n    tau = np.asarray(maturity, dtype=np.float64)\n    return np.asarray(s * np.exp((r - y) * tau), dtype=np.float64)\n",
        None,
    ),
    (
        "sign flip that normalization makes of a name",
        "pkg.formulas",
        "\n\ndef spot_discount(spot, seasonal_premium):\n    \"\"\"Spot proxy discount.\"\"\"\n    return spot * np.exp(-seasonal_premium)\n",
        None,
    ),
    (
        "compound premium in the whole return of a formula in another module",
        "pkg.user",
        "def cost_of_carry_forward(spot, rate, convenience_yield, maturity):\n    \"\"\"Cost-of-carry forward.\"\"\"\n    s = np.asarray(spot, dtype=np.float64)\n    r = np.asarray(rate, dtype=np.float64)\n    y = np.asarray(convenience_yield, dtype=np.float64)\n    tau = np.asarray(maturity, dtype=np.float64)\n    return np.asarray(s * np.exp((r - y) * tau), dtype=np.float64)\n",
        None,
    ),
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
        "one-named-op commuted maximum around another call (ram_with_minram)",
        "pkg.user",
        "def ram_with_minram(f_max, frm, fav, f_ref, min_ram):\n    fm = np.asarray(f_max, dtype=np.float64)\n    return np.maximum(min_ram * fm, ram_from_reference(fm, frm, fav, f_ref))\n",
        None,
    ),
    (
        "operator-only formula with the same names (residual_load_error)",
        "pkg.user",
        "def residual_load_error(load, wind, solar, forecast_residual):\n    return np.asarray(\n        np.asarray(load, dtype=np.float64)\n        - np.asarray(wind, dtype=np.float64)\n        - np.asarray(solar, dtype=np.float64)\n        - np.asarray(forecast_residual, dtype=np.float64),\n        dtype=np.float64,\n    )\n",
        Some("`residual_load` from `pkg.formulas` as part of a longer sum or product"),
    ),
    (
        "operator-only pair in one module (lp_constraint_slack)",
        "pkg.formulas",
        "\n\ndef lp_constraint_slack(a_mat, x, b_vec):\n    return a_mat @ x - b_vec\n",
        None,
    ),
    (
        "operator-only mirrored stationarity residuals in one module",
        "pkg.user",
        "def generator_stationarity_residual(price, variable_cost, mu_lower, mu_upper):\n    return price - variable_cost + mu_lower - mu_upper\n\n\ndef demand_stationarity_residual(marginal_utility, price, mu_lower, mu_upper):\n    return marginal_utility - price + mu_lower - mu_upper\n",
        None,
    ),
    (
        "operator-only affine pair in one module",
        "pkg.user",
        "def scale_shift_covariance(sigma, a, b):\n    return a * sigma + b\n\n\ndef linear_trend(t, a0, a1):\n    return a0 + a1 * t\n",
        None,
    ),
    (
        "two-named-op pair across coercions (weighted_avg_price)",
        "pkg.formulas",
        "\n\ndef weighted_avg_price(prices, weights):\n    return np.vdot(prices, weights) / np.sum(weights)\n",
        Some("`capture_price` in `pkg.formulas` and `weighted_avg_price`"),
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
    let base_formulas = file_expressions(&crate::syntax::parse(FORMULAS).root());
    let empty_site = file_expressions(&crate::syntax::parse("").root());
    for &(label, module, code, expected) in ROWS {
        let combined;
        let parsed_site;
        let (site_path, formulas, site) = if module == "pkg.formulas" {
            combined = file_expressions(&crate::syntax::parse(&format!("{FORMULAS}{code}")).root());
            ("pkg/formulas.py", &combined, &empty_site)
        } else {
            let site_path = match module {
                "pkg.user" => "pkg/user.py",
                "pkg.sub.user" => "pkg/sub/user.py",
                _ => "other/user.py",
            };
            parsed_site = file_expressions(
                &crate::syntax::parse(&format!("import numpy as np\n\n\n{code}")).root(),
            );
            (site_path, &base_formulas, &parsed_site)
        };
        let files = [
            ("pkg/formulas.py", Some("pkg.formulas"), formulas),
            (site_path, Some(module), site),
        ];
        let found: Vec<String> = inline_expressions(&files, &[])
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

/// One row: a label, the `allowed-duplicates` names listed together, and whether the
/// `capture_price`/`weighted_avg_price` pair is still reported.
type AllowedRow = (&'static str, &'static [&'static str], bool);

/// Pairs honor `[tool.xpd] allowed-duplicates` like `duplicate-definition` and stay reported by
/// default (dynd/xpd#129).
const ALLOWED_ROWS: &[AllowedRow] = &[
    ("no entry", &[], true),
    (
        "both functions in one entry",
        &["capture_price", "weighted_avg_price"],
        false,
    ),
    (
        "module-qualified names",
        &[
            "pkg.formulas:capture_price",
            "pkg.formulas:weighted_avg_price",
        ],
        false,
    ),
    (
        "one function with another name",
        &["capture_price", "residual_load"],
        true,
    ),
];

#[test]
fn inline_exported_expression_allowed_duplicates_table() {
    let code = format!(
        "{FORMULAS}\n\ndef weighted_avg_price(prices, weights):\n    return np.vdot(prices, weights) / np.sum(weights)\n"
    );
    let expressions = file_expressions(&crate::syntax::parse(&code).root());
    let files = [("pkg/formulas.py", Some("pkg.formulas"), &expressions)];
    for &(label, names, reported) in ALLOWED_ROWS {
        let group: BTreeSet<String> = names.iter().map(|&name| name.to_owned()).collect();
        let groups = [&group];
        let allowed = if names.is_empty() {
            &[][..]
        } else {
            &groups[..]
        };
        let pairs = inline_expressions(&files, allowed)
            .into_iter()
            .filter(|f| f.places.len() == 2)
            .count();
        assert_eq!(pairs, usize::from(reported), "{label}");
    }
}

/// One row: a label, the code of a site module in `pkg`, the 1-based line of the reported
/// site, the formula, and that line once `inline_expression_edit` rewrites it, or `None` when
/// it leaves the site alone.
type EditRow = (
    &'static str,
    &'static str,
    usize,
    &'static str,
    Option<&'static str>,
);

/// The executable fix writes the suggested call over the matched expression, spells a binding
/// by the local that holds it, keeps the other terms of a longer sum or product, parenthesizes
/// them inside a looser operator, keeps a coercion around the call and drops the `.item()` of
/// the copy (dynd/xpd#129). A statement holding a comment, a chain a local widened, a binding
/// only a substituted local computes, a call that would read a name the function rebinds, a site function that binds the formula's name, an
/// untrusted compound binding, and a line without a copy get no edit.
const EDIT_ROWS: &[EditRow] = &[
    (
        "whole copy through a local",
        "def f(prices, gen):\n    capture = np.vdot(prices, gen) / np.sum(gen)\n    return capture\n",
        2,
        "capture_price",
        Some("    capture = capture_price(prices, gen)"),
    ),
    (
        "bindings spelled by their locals",
        "def f(prices, gen):\n    p = np.asarray(prices, dtype=np.float64)\n    w = gen[1:]\n    return np.vdot(p, w) / np.sum(w)\n",
        4,
        "capture_price",
        Some("    return capture_price(p, w)"),
    ),
    (
        "coercion kept and item dropped",
        "def f(prices, gen):\n    a = float(np.vdot(prices, gen) / np.sum(gen))\n    return a + (np.vdot(gen, prices) / np.sum(prices)).item()\n",
        3,
        "capture_price",
        Some("    return a + capture_price(gen, prices)"),
    ),
    (
        "coercion kept around a whole copy",
        "def f(prices, gen):\n    return float(np.vdot(prices, gen) / np.sum(gen))\n",
        2,
        "capture_price",
        Some("    return float(capture_price(prices, gen))"),
    ),
    (
        "longer quotient keeps the other divisor",
        "def f(prices, gen, mean_price):\n    return np.vdot(prices, gen) / np.sum(gen) / mean_price\n",
        2,
        "capture_price",
        Some("    return capture_price(prices, gen) / mean_price"),
    ),
    (
        "longer product inside a sum",
        "def f(x, p, g, w):\n    return x + np.vdot(p, g) / np.sum(g) * w\n",
        2,
        "capture_price",
        Some("    return x + (capture_price(p, g) * w)"),
    ),
    (
        "longer sum keeps the other signed terms",
        "def f(load, wind, solar, other):\n    return load - wind - other - solar\n",
        2,
        "residual_load",
        Some("    return residual_load(load, wind, solar) - other"),
    ),
    (
        "binding only a substituted local computes",
        "def spot_scale(x, a, b):\n    e = np.exp(a + b)\n    return x * e\n",
        3,
        "spot_proxy",
        None,
    ),
    (
        "one-named-op formula stays untouched even when compound binding is spelled",
        "def spot_scale(x, a, b):\n    return x * np.exp(a + b)\n",
        2,
        "spot_proxy",
        None,
    ),
    (
        "longer product widened by a local",
        "def f(prices, gen, a, b):\n    scale = a * b\n    return scale * np.vdot(prices, gen) / np.sum(gen)\n",
        3,
        "capture_price",
        None,
    ),
    (
        "compound binding with a shared word",
        "def black_scholes_call(spot, volatility, strike, rate, maturity):\n    value = lognormal_option(spot * np.exp(rate * maturity), strike, volatility * volatility * maturity, \"call\", discount=np.exp(-rate * maturity))\n    return value\n",
        2,
        "black76_call",
        Some(
            "    value = black76_call(spot * np.exp(rate * maturity), strike, volatility, rate, maturity)",
        ),
    ),
    (
        "compound binding without a shared word",
        "def premium(spot, volatility, strike, rate, maturity):\n    value = lognormal_option(spot * np.exp(rate * maturity), strike, volatility * volatility * maturity, \"call\", discount=np.exp(-rate * maturity))\n    return value\n",
        2,
        "black76_call",
        None,
    ),
    (
        "comment inside the statement",
        "def f(prices, gen):\n    capture = (\n        np.vdot(prices, gen)  # revenue\n        / np.sum(gen)\n    )\n    return capture\n",
        2,
        "capture_price",
        None,
    ),
    (
        "input rebound in a loop",
        "def f(p, g):\n    total = np.sum(g)\n    for _ in range(2):\n        g = g * 2\n    return np.vdot(p, g) / total\n",
        5,
        "capture_price",
        None,
    ),
    (
        "parameter rebound before the copy",
        "def f(volume, quantities):\n    volume = min(volume, 3.0)\n    q = np.asarray(quantities)\n    before = np.cumulative_sum(q, include_initial=True)[:-1]\n    return np.vdot(q, before) / np.sum(volume)\n",
        5,
        "capture_price",
        None,
    ),
    (
        "site function binds the formula's name",
        "def f(prices, gen, capture_price):\n    return np.vdot(prices, gen) / np.sum(gen)\n",
        2,
        "capture_price",
        None,
    ),
    (
        "other line",
        "def f(prices, gen):\n    capture = np.vdot(prices, gen) / np.sum(gen)\n    return capture\n",
        1,
        "capture_price",
        None,
    ),
];

#[test]
fn inline_expression_edit_boundary_table() {
    let formulas = crate::syntax::parse(FORMULAS);
    for &(label, code, line, formula, expected) in EDIT_ROWS {
        let source = format!("import numpy as np\n{code}");
        let site = crate::syntax::parse(&source);
        let edit = inline_expression_edit(
            (&site.root(), "pkg.user"),
            line + 1,
            (&formulas.root(), "pkg.formulas"),
            formula,
        );
        let rewritten = edit.map(|(range, text)| {
            let mut out = source.clone();
            out.replace_range(range, &text);
            out.lines().nth(line).unwrap_or_default().to_owned()
        });
        assert_eq!(rewritten.as_deref(), expected, "{label}");
    }
}
