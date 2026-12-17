"""Loops and formulas that NumPy computes in one call, and the forms left alone.

A line that xpd reports ends with a comment that names the rule. Each function returns what the
code computes.
"""

import numpy as np
from numpy.lib.stride_tricks import sliding_window_view


def rolling_ratios(fuel: np.ndarray, power: np.ndarray, window: int) -> np.ndarray:
    out = np.full(power.size, np.nan)
    for end in range(window, power.size + 1):  # xpd: sliding-window-loop
        x, y = fuel[end - window : end], power[end - window : end]
        centered = x - x.mean()
        out[end - 1] = np.vdot(centered, y - y.mean()) / np.vdot(centered, centered)
    return out


def trend(series: np.ndarray, lookback: int) -> np.ndarray:
    position = np.zeros(series.size)
    for t in range(lookback, series.size - 1):  # xpd: sliding-window-loop
        position[t] = 1.0 if series[t] > np.mean(series[t - lookback : t]) else 0.0
    return position


def changepoints(values: np.ndarray, half: int, threshold: float) -> np.ndarray:
    flags = np.zeros(values.size, dtype=bool)
    for t in range(2 * half - 1, values.size):  # xpd: sliding-window-loop
        recent = values[t - half + 1 : t + 1]
        flags[t] = abs(recent.mean() - values[: t + 1].mean()) > threshold
    return flags


def native_trend(series: np.ndarray, lookback: int) -> np.ndarray:
    trailing = sliding_window_view(series[:-2], lookback).mean(axis=1)
    return (series[lookback:-1] > trailing).astype(float)


def best_split(vals: np.ndarray, g: np.ndarray) -> int:
    g_left = 0.0
    best, where = -np.inf, 0
    for i in range(vals.size - 1):  # xpd: running-sum-loop
        g_left += g[i]
        if g_left > best:
            best, where = g_left, i
    return where


def trajectory(start: np.ndarray, flows: np.ndarray) -> np.ndarray:
    s = np.empty_like(flows)
    s[:, 0] = start + flows[:, 0]
    for t in range(1, flows.shape[1]):  # xpd: running-sum-loop
        s[:, t] = s[:, t - 1] + flows[:, t]
    return s


def stick_to_gaps(fractions: np.ndarray) -> np.ndarray:
    gaps = np.empty(fractions.size)
    remaining = 1.0
    for idx, frac in enumerate(np.clip(fractions, 0.0, 1.0).tolist()):  # xpd: stick-breaking-loop
        gap = remaining * frac
        gaps[idx] = gap
        remaining -= gap
    return gaps


def gaps_to_stick(gaps: np.ndarray) -> np.ndarray:
    fractions = np.empty(gaps.size)
    remaining = 1.0
    for idx, gap in enumerate(gaps.tolist()):  # xpd: stick-breaking-loop
        fractions[idx] = min(max(gap / remaining, 0.0), 1.0) if remaining > 1e-12 else 0.0
        remaining -= gap
    return fractions


def budget(costs: np.ndarray, total: float) -> float:
    left = total
    for cost in costs.tolist():
        left -= cost
    return left


def slopes(curves: np.ndarray, grid: np.ndarray) -> np.ndarray:
    gap = np.diff(grid)
    step = np.diff(curves, axis=1) / gap
    blank = np.full((curves.shape[0], 1), np.nan)
    left = np.concatenate([blank, step], axis=1)
    right = np.concatenate([step, blank], axis=1)
    left_gap = np.concatenate([[np.nan], gap])
    right_gap = np.concatenate([gap, [np.nan]])
    return (left_gap * right + right_gap * left) / (left_gap + right_gap)  # xpd: nonuniform-central-difference


def blend(a: np.ndarray, b: np.ndarray, wa: float, wb: float) -> np.ndarray:
    return (wa * a + wb * b) / (wa + wb)


def error_covariance(errors: np.ndarray, ddof: int) -> np.ndarray:
    n_samples = errors.shape[0]
    bias = np.mean(errors, axis=0)
    centered = errors - bias[None, :]
    cov = (centered.T @ centered) / (n_samples - ddof)  # xpd: manual-covariance
    return 0.5 * (cov + cov.T)


def native_covariance(errors: np.ndarray, ddof: int) -> np.ndarray:
    return np.atleast_2d(np.cov(errors, rowvar=False, ddof=ddof))


def gram(design: np.ndarray, n: int) -> np.ndarray:
    return (design.T @ design) / (n - 1)
