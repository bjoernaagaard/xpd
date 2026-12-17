"""SciPy statistics called once per column of a loop, and the loops left alone.

A line that xpd reports ends with a comment that names the rule. Each function returns what the
code computes.
"""

from scipy import stats
from scipy.stats import spearmanr, ttest_ind


def correlations(df, X, y, features):
    rho = {c: spearmanr(df[c], y).statistic for c in features}  # xpd: stats-in-column-loop
    r = [stats.pearsonr(X[:, j], y).statistic for j in range(X.shape[1])]  # xpd: stats-in-column-loop
    return rho, r


def tests(a, b, features):
    out = {}
    for col in features:
        out[col] = ttest_ind(a[col], b[col]).pvalue  # xpd: stats-in-column-loop, ttest-constant-sample
    return out


def per_fold(y, pred, folds):
    return [stats.pearsonr(y[va], pred[va]).statistic for _, va in folds]


def per_group(groups):
    return [stats.ttest_ind(g["a"], g["b"]).pvalue for g in groups]  # xpd: ttest-constant-sample
