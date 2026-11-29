"""Reductions of one column or one row per pass of a loop, and the forms left alone.

A line that xpd reports ends with a comment that names the rule. Each function returns what the
code computes.
"""

import numpy as np


def per_column(X, shap_values, features):
    means = np.zeros(X.shape[1])
    for j in range(X.shape[1]):
        means[j] = np.nanmean(X[:, j])  # xpd: axis-reduce-loop
    importance = [np.mean(np.abs(shap_values[:, j])) for j, _ in enumerate(features)]  # xpd: axis-reduce-loop
    return means, importance


def per_group(shap_values, groups):
    return {g: np.abs(shap_values[:, idx].sum(axis=1)).mean() for g, idx in groups.items()}  # xpd: axis-reduce-loop


def per_target(X, y):
    return [np.corrcoef(X[:, j], y)[0, 1] for j in range(X.shape[1])]  # xpd: axis-reduce-loop


def per_row(X, centre):
    out = np.zeros(len(X))
    for i in range(len(X)):
        out[i] = np.linalg.norm(X[i] - centre)  # xpd: axis-reduce-loop
    return out


def left_alone(X, arrays, y):
    with_axis = [np.mean(X[:, j], axis=0) for j in range(X.shape[1])]
    one_column = [np.mean(X[:, 0]) * k for k in range(3)]
    ragged = [np.linalg.norm(a) for a in arrays]
    kept = [j for j in range(X.shape[1]) if np.count_nonzero(y[:, j] == 1) > 0]
    return with_axis, one_column, ragged, kept
