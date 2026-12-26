//! Which short functions `untangle/duplicate-definition` reports as copies.

use xpd_python::SyntaxView;
use xpd_rules::lookalikes::{definitions, workspace_duplicate_findings};

/// One row: a label, the function in the first file, the function in the second file, and
/// whether `duplicate-definition` reports the two as one group.
type Row = (&'static str, &'static str, &'static str, bool);

/// Short module functions match when their bodies are equal with parameters and assigned names
/// bound by first use (dynd/xpd#114). The scikit-com copies of `integer_scalar` sit near 20 body
/// tokens, under the old 40-token floor; the two OU variance helpers take their parameters in
/// another order. Bodies without a call or attribute, swapped operands, other free names, and
/// pairs of private names stay apart.
const ROWS: &[Row] = &[
    (
        "integer_scalar copy under 40 tokens",
        "def integer_scalar(value: object) -> bool:\n    \"\"\"Doc.\"\"\"\n    return isinstance(value, (int, np.integer)) and not isinstance(value, bool)\n",
        "def gas_storage_integer(value: object) -> bool:\n    return isinstance(value, (int, np.integer)) and not isinstance(value, bool)\n",
        true,
    ),
    (
        "renamed parameter",
        "def integer_scalar(value):\n    return isinstance(value, (int, np.integer)) and not isinstance(value, bool)\n",
        "def is_nonbool_int(val):\n    return isinstance(val, (int, np.integer)) and not isinstance(val, bool)\n",
        true,
    ),
    (
        "permuted parameters",
        "def ou_variance(dt, kappa, eta):\n    return eta**2 * dt * exprel(-2.0 * kappa * dt).item()\n",
        "def ou_conditional_variance(reversion, volatility, tau):\n    return volatility**2 * tau * exprel(-2.0 * reversion * tau).item()\n",
        true,
    ),
    (
        "swapped operand roles",
        "def ou_variance(dt, kappa, eta):\n    return eta**2 * dt * exprel(-2.0 * kappa * dt).item()\n",
        "def other_variance(dt, kappa, eta):\n    return eta**2 * dt * exprel(-2.0 * kappa * eta).item()\n",
        false,
    ),
    (
        "other free name",
        "def integer_scalar(value):\n    return isinstance(value, (int, np.integer)) and not isinstance(value, bool)\n",
        "def text_scalar(value):\n    return isinstance(value, (str, np.integer)) and not isinstance(value, bool)\n",
        false,
    ),
    (
        "arithmetic without a call",
        "def lp_constraint_slack(a_mat, x, b_vec):\n    return a_mat @ x - b_vec + a_mat @ x - b_vec\n",
        "def residual(a, z, b):\n    return a @ z - b + a @ z - b\n",
        false,
    ),
    (
        "both names private",
        "def _integer(value):\n    return isinstance(value, (int, np.integer)) and not isinstance(value, bool)\n",
        "def _is_int(value):\n    return isinstance(value, (int, np.integer)) and not isinstance(value, bool)\n",
        false,
    ),
    (
        "same callee, other messages",
        "def finite_bid_array(values):\n    return finite_real_array(values, \"Bids must be rectangular\", \"Bids must be finite\")\n",
        "def real_spectral_array(values):\n    return finite_real_array(values, \"Spectra must be rectangular\", \"Spectra must be finite\")\n",
        false,
    ),
    (
        "renamed local assigned by a skipped coercion",
        "def validate(values):\n    data = np.asarray(values)\n    if data.dtype.kind not in 'iuf' or not np.isfinite(data).all():\n        raise ValueError('finite inputs required')\n    return np.asarray(data, dtype=np.float64)\n",
        "def convert(values):\n    array = np.asarray(values)\n    if array.dtype.kind not in 'iuf' or not np.isfinite(array).all():\n        raise ValueError('finite inputs required')\n    return np.asarray(array, dtype=np.float64)\n",
        true,
    ),
    (
        "under the short-clone floor",
        "def size_of(x):\n    return len(x)\n",
        "def count(y):\n    return len(y)\n",
        false,
    ),
    (
        "vdot with item wrapper drops below short-clone floor (generator_hourly_rent vs linear_lp_objective)",
        "def generator_hourly_rent(a, mu_cap):\n    return np.vdot(a, mu_cap).item()\n",
        "def linear_lp_objective(c, x):\n    return np.vdot(c, x).item()\n",
        false,
    ),
    (
        "asarray around product normalizes to pure arithmetic (hadamard_quanto_series vs mvo_complementarity_residual)",
        "def hadamard_quanto_series(rad, spot):\n    return np.asarray(rad * spot, dtype=np.float64)\n",
        "def mvo_complementarity_residual(lam, slack):\n    return np.asarray(lam * slack, dtype=np.float64)\n",
        false,
    ),
    (
        "non-parameter int vs str cast stays distinct",
        "def int_dot_sum(a, b):\n    return int(np.vdot(a, b) + np.sum(a))\n",
        "def str_dot_sum(x, y):\n    return str(np.vdot(x, y) + np.sum(x))\n",
        false,
    ),
];

#[test]
fn short_clone_boundary_table() {
    for &(label, first, second, expected) in ROWS {
        let a = definitions(SyntaxView::parse(first).root(first));
        let b = definitions(SyntaxView::parse(second).root(second));
        let files = [("pkg/a.py", a.as_slice()), ("pkg/b.py", b.as_slice())];
        let found = !workspace_duplicate_findings(&files, &[]).is_empty();
        assert_eq!(found, expected, "{label}");
    }
}
