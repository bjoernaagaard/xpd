"""SciPy tests that warn when every value of the sample is equal, and the guarded forms left alone.

A line that xpd reports ends with a comment that names the rule. Each function returns what the
code computes.
"""

import warnings

import numpy as np
from scipy import stats
from scipy.stats import mstats
from scipy.stats import ttest_1samp, ttest_ind, ttest_rel


def mean_interval(replicates: np.ndarray, level: float) -> tuple[float, float]:
    result = stats.ttest_1samp(replicates, 0.0)  # xpd: ttest-constant-sample
    low, high = result.confidence_interval(level)
    return float(low), float(high)


def shift_pvalue(sample: np.ndarray, baseline: float) -> float:
    return float(ttest_1samp(sample, baseline, alternative="greater").pvalue)  # xpd: ttest-constant-sample


def paired_shift(before: np.ndarray, after: np.ndarray) -> float:
    return float(ttest_rel(after, before).statistic)  # xpd: ttest-constant-sample


def group_pvalue(treated: np.ndarray, control: np.ndarray) -> float:
    return float(stats.ttest_ind(treated, control, equal_var=False).pvalue)  # xpd: ttest-constant-sample


def guarded_interval(replicates: np.ndarray, level: float) -> tuple[float, float]:
    if np.ptp(replicates) == 0:
        return float(replicates[0]), float(replicates[0])
    low, high = stats.ttest_1samp(replicates, 0.0).confidence_interval(level)
    return float(low), float(high)


def quiet_statistic(sample: np.ndarray) -> float:
    with warnings.catch_warnings():
        warnings.simplefilter("ignore", RuntimeWarning)
        return float(stats.ttest_1samp(sample, 0.0).statistic)


def masked_statistic(sample: np.ndarray) -> float:
    return float(mstats.ttest_1samp(sample, 0.0).statistic)


def guarded_paired_interval(execution: np.ndarray, post: np.ndarray, level: float) -> tuple[float, float]:
    diff = execution - post
    if np.ptp(diff) == 0:
        return float(diff[0]), float(diff[0])
    low, high = ttest_rel(execution, post).confidence_interval(level)
    return float(low), float(high)


def guarded_group_pvalue(treated: np.ndarray, control: np.ndarray) -> float:
    if np.ptp(treated) == 0 or np.ptp(control) == 0:
        return float(np.mean(treated) == np.mean(control))
    return float(ttest_ind(treated, control).pvalue)


def quiet_group_statistic(treated: np.ndarray, control: np.ndarray) -> float:
    with warnings.catch_warnings():
        warnings.filterwarnings("ignore", category=RuntimeWarning)
        return float(stats.ttest_ind(treated, control).statistic)


def masked_paired_statistic(before: np.ndarray, after: np.ndarray) -> float:
    return float(mstats.ttest_rel(after, before).statistic)


def summary_statistic(mean1: float, std1: float, mean2: float, std2: float, nobs: int) -> float:
    return float(stats.ttest_ind_from_stats(mean1, std1, nobs, mean2, std2, nobs).statistic)
