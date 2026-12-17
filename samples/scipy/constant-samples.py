"""SciPy tests that warn when every value of the sample is equal, and the guarded forms left alone.

A line that xpd reports ends with a comment that names the rule. Each function returns what the
code computes.
"""

import warnings

import numpy as np
from scipy import stats
from scipy.stats import mstats
from scipy.stats import ttest_1samp


def mean_interval(replicates: np.ndarray, level: float) -> tuple[float, float]:
    result = stats.ttest_1samp(replicates, 0.0)  # xpd: ttest-constant-sample
    low, high = result.confidence_interval(level)
    return float(low), float(high)


def shift_pvalue(sample: np.ndarray, baseline: float) -> float:
    return float(ttest_1samp(sample, baseline, alternative="greater").pvalue)  # xpd: ttest-constant-sample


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
