"""Weighted quantiles that NumPy 2.5 computes, and same_kind casts used as real-input checks.

A line that xpd reports ends with a comment that names the rule. Each function returns what the
code computes. The weighted quantiles that raise are in traps.py.
"""

import numpy as np


def weighted_quantiles(x: np.ndarray, w: np.ndarray, method: str) -> list[np.ndarray]:
    return [
        np.quantile(x, 0.5, weights=w, method="inverted_cdf"),
        np.percentile(x, 90, method="inverted_cdf", weights=w),
        np.quantile(x, 0.5, method="median_unbiased"),
        np.quantile(x, 0.5),
        np.quantile(x, 0.5, weights=w, method=method),
    ]


def real_values(values) -> np.ndarray:
    try:
        result = np.asarray(values).astype(float, casting="same_kind", copy=False)  # xpd: same-kind-real-check
    except TypeError as exc:
        raise ValueError("values must be real") from exc
    return result


def real_values_by_kind(values) -> np.ndarray:
    array = np.asarray(values)
    if array.dtype.kind not in "iuf":
        raise ValueError("values must be real")
    return array.astype(float, copy=False)


def casts(values: np.ndarray) -> list[np.ndarray]:
    return [
        values.astype(np.float64, casting="same_kind"),  # xpd: same-kind-real-check
        values.astype(dtype="float64", casting="same_kind"),  # xpd: same-kind-real-check
        values.astype(np.int64, casting="same_kind"),
        values.astype(float, casting="unsafe"),
        values.astype(float),
    ]
