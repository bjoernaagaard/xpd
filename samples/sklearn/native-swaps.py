"""NumPy and SciPy code that a scikit-learn estimator, metric or splitter computes, and the forms left alone.

A line that xpd reports ends with a comment that names the rule. Each function returns what the
code computes.
"""

import numpy as np
from scipy.optimize import linprog
from sklearn.base import BaseEstimator
from sklearn.model_selection import KFold


def quantile_fit(x: np.ndarray, y: np.ndarray, p: float) -> np.ndarray:
    result = linprog(  # xpd: pinball-linprog
        -y,
        A_eq=np.vstack((np.ones(y.size), x.T)),
        b_eq=np.zeros(x.shape[1] + 1),
        bounds=(p - 1, p),
    )
    return -result.eqlin.marginals


def box_lp(cost: np.ndarray) -> np.ndarray:
    return linprog(cost, bounds=(0, 1)).x


def classification_power(y_true, y_pred) -> float:
    return float(np.mean(np.asarray(y_true) == np.asarray(y_pred)))  # xpd: manual-accuracy


def hit_rate(y, predictions) -> float:
    return float(np.mean(y == predictions))  # xpd: manual-accuracy


def same_cells(grid: np.ndarray, other: np.ndarray) -> float:
    return float(np.mean(grid == other))


def predictive_power(y_true, y_pred) -> tuple[float, float]:
    yt = np.asarray(y_true)
    yp = np.asarray(y_pred)
    n0 = int(np.count_nonzero(yp == 0))
    n1 = int(np.count_nonzero(yp == 1))
    q0 = np.count_nonzero((yt == 0) & (yp == 0)) / n0  # xpd: manual-precision
    q1 = np.sum((yt == 1) & (yp == 1)) / n1  # xpd: manual-precision
    return q0, q1


def both_positive(a: np.ndarray, b: np.ndarray) -> int:
    return int(np.count_nonzero((a > 0) & (b > 0)))


def standardize_features(x: np.ndarray) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    mean = np.mean(x, axis=0)
    scale = np.std(x, axis=0)
    scale = np.where(scale > 1e-12, scale, 1.0)  # xpd: manual-standardization
    return (x - mean) / scale, mean, scale


def scaled(x: np.ndarray) -> np.ndarray:
    return (x - x.mean(0)) / np.where(x.std(0) > 1e-9, x.std(0), 1)  # xpd: manual-standardization


def unit_slope(high: np.ndarray, low: np.ndarray, capacity: np.ndarray) -> np.ndarray:
    return (high - low) / np.where(capacity > 0.0, capacity, 1.0)


def clipped(weights: np.ndarray) -> np.ndarray:
    return np.where(weights > 0.0, weights, np.nan)


class ValidationSplitter(BaseEstimator):
    def __init__(self, n_folds: int = 5) -> None:
        self.n_folds = n_folds

    def split(self, n_rows: int) -> list[tuple[np.ndarray, np.ndarray]]:
        rows = np.arange(n_rows)
        blocks = np.array_split(rows, self.n_folds + 1)  # xpd: array-split-rolling-origin
        return [(rows[: blocks[k][0]], blocks[k]) for k in range(1, self.n_folds + 1)]

    def blocked(self, n_rows: int) -> list[tuple[np.ndarray, np.ndarray]]:
        return list(KFold(self.n_folds).split(np.arange(n_rows)))


def chunks(rows: np.ndarray, k: int) -> list[np.ndarray]:
    return np.array_split(rows, k + 1)


def lasso_row(gram: np.ndarray, cross: np.ndarray, beta: np.ndarray, penalty: float) -> np.ndarray:
    for _ in range(100):
        for j in range(beta.size):
            partial = cross[j] - gram[j] @ beta + gram[j, j] * beta[j]
            beta[j] = np.sign(partial) * max(abs(partial) - penalty, 0.0) / gram[j, j]
    return beta


def graphical_precision(sample: np.ndarray, penalty: float, sweeps: int) -> np.ndarray:
    covariance = sample + penalty * np.eye(len(sample))
    coefficients = np.zeros_like(sample)
    indices = np.arange(len(sample))
    for _ in range(sweeps):
        for i in indices:
            other = indices != i
            gram = covariance[other][:, other]  # xpd: graphical-lasso-loop
            beta = lasso_row(gram, sample[other, i], coefficients[i, other], penalty)
            coefficients[i, other] = beta
            covariance[i, other] = covariance[other, i] = gram @ beta
    variances = np.diag(sample) - (coefficients * covariance).sum(axis=1)
    return (np.eye(len(sample)) - coefficients) / variances[:, None]


def conditional_covariances(covariance: np.ndarray) -> list[np.ndarray]:
    rest = np.arange(len(covariance))
    blocks = []
    for row in rest:
        others = rest[rest != row]
        beta = covariance[others, row] / covariance[row, row]
        blocks.append(covariance[np.ix_(others, others)] - np.outer(beta, covariance[row, others]))
    return blocks


def shifted_box_lp(cost: np.ndarray, lower: float) -> np.ndarray:
    return linprog(cost, bounds=(lower - 1, 2)).x
