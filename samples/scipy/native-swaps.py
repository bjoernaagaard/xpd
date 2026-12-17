"""NumPy and Python code that a SciPy function computes, and the forms left alone.

A line that xpd reports ends with a comment that names the rule. Each function returns what the
code computes.
"""

import math

import numpy as np
from scipy.linalg import issymmetric
from scipy.optimize import LinearConstraint, brentq, milp
from scipy.special import exprel
from scipy.stats import median_abs_deviation, norm, rankdata

MAD_SCALE: float = 1.0 / norm.ppf(0.75).item()


def permutation_pvalue(values: np.ndarray, n: int, seed: int) -> float:
    rng = np.random.default_rng(seed)
    observed = abs(np.corrcoef(values[:-1], values[1:])[0, 1])
    shuffled = rng.permuted(np.tile(values, (n, 1)), axis=1)  # xpd: hand-rolled-permutation-test
    reference = np.array([abs(np.corrcoef(row[:-1], row[1:])[0, 1]) for row in shuffled])
    return (1 + int(np.count_nonzero(reference >= observed))) / (1 + n)


def bootstrap_means(values: np.ndarray, n: int, seed: int) -> np.ndarray:
    rng = np.random.default_rng(seed)
    return rng.choice(values, size=(n, values.size)).mean(axis=1)


def sample_expectile(sample: np.ndarray, tau: float) -> float:
    values = np.sort(sample)
    lower = np.cumsum(values)
    upper = np.cumulative_sum(values[::-1], include_initial=True)[-2::-1]
    k = np.arange(1, values.size + 1)
    means = ((1 - tau) * lower + tau * upper) / ((1 - tau) * k + tau * (values.size - k))  # xpd: hand-rolled-expectile
    split = max(1, int(np.count_nonzero(means > values)))
    return float(means[split - 1])


def robust_scales(data: np.ndarray) -> tuple[np.ndarray, np.ndarray, np.ndarray, np.ndarray]:
    mad = median_abs_deviation(data)
    a = 1.4826 * median_abs_deviation(data)  # xpd: normal-consistent-mad
    b = median_abs_deviation(data, axis=1) / norm.ppf(0.75)  # xpd: normal-consistent-mad
    c = MAD_SCALE * mad  # xpd: normal-consistent-mad
    return a, b, c, median_abs_deviation(data, scale="normal")


def check_symmetric(matrix: np.ndarray, other: np.ndarray) -> bool:
    if not np.array_equal(matrix, matrix.T):  # xpd: exact-symmetry-check
        raise ValueError("matrix must be symmetric")
    return issymmetric(matrix) and np.array_equal(matrix, other)


def ou_std(sigma: float, alpha: float, dt: float) -> float:
    return sigma * math.sqrt(-math.expm1(-2.0 * alpha * dt) / (2.0 * alpha))  # xpd: expm1-over-rate


def ou_variance(sigma: np.ndarray, alpha: float, dt: float) -> np.ndarray:
    var = sigma**2 * (-np.expm1(-2.0 * alpha * dt)) / (2.0 * alpha)  # xpd: expm1-over-rate
    return var + sigma**2 * dt * exprel(-2.0 * alpha * dt)


def decay(alpha: float, dt: float) -> float:
    return -math.expm1(-alpha * dt) / alpha


def reserve(excess, lo: float) -> float:
    hi = max(lo + 1.0, 1.0)
    while excess(hi) < 0.0:  # xpd: bracket-doubling-loop
        hi *= 2.0
    return brentq(excess, lo, hi)


def offer_costs(excess, demand: np.ndarray, lowest: float) -> np.ndarray:
    low = np.full_like(demand, lowest)
    high = low + 1.0
    while np.any(short := excess(high, demand) < 0.0):  # xpd: bracket-doubling-loop
        high = np.where(short, 2.0 * high - lowest, high)
    return high


def grid_size(n: int) -> int:
    size = 1
    while size < n:
        size *= 2
    return size


def density(z: np.ndarray, u: float, prob: float) -> tuple[np.ndarray, float, np.ndarray]:
    dense = np.exp(-0.5 * z * z) / np.sqrt(2.0 * np.pi)  # xpd: hand-written-normal-pdf
    chance = math.exp(-0.5 * u * u) / math.sqrt(2.0 * math.pi) * prob  # xpd: hand-written-normal-pdf
    return dense, chance, np.exp(-0.5 * z * z)


def row_spearman(left: np.ndarray, right: np.ndarray) -> np.ndarray:
    x = rankdata(left, axis=1)
    y = rankdata(right, axis=1)
    x -= x.mean(axis=1, keepdims=True)  # xpd: row-wise-spearman
    y -= y.mean(axis=1, keepdims=True)  # xpd: row-wise-spearman
    denom = np.linalg.norm(x, axis=1) * np.linalg.norm(y, axis=1)
    return np.einsum("ij,ij->i", x, y) / denom


def demeaned(panel: np.ndarray) -> np.ndarray:
    panel -= panel.mean(axis=1, keepdims=True)
    return panel


def reserve_schedule(n_var: int, cost: np.ndarray) -> np.ndarray:
    rows: list[np.ndarray] = []
    lower: list[float] = []

    def add(columns: list[int], values: list[float], low: float) -> None:
        row = np.zeros(n_var)
        row[columns] = values
        rows.append(row)  # xpd: dense-constraint-rows
        lower.append(low)

    add([0, 1], [1.0, -1.0], 0.0)
    add([1], [1.0], 1.0)
    constraint = LinearConstraint(np.asarray(rows), np.asarray(lower), np.inf)
    return milp(cost, constraints=[constraint]).x


def stacked(n_var: int) -> np.ndarray:
    rows = []
    for k in range(n_var):
        row = np.zeros(n_var)
        row[k] = 1.0
        rows.append(row)
    return np.asarray(rows)
