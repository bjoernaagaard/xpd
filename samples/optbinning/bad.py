"""Positive samples covering every rule in the optbinning pack."""

import optbinning
from optbinning import (
    BinningProcess,
    ContinuousOptimalBinning,
    OptimalBinning,
    Scorecard,
)


def train_test_split(*args, **kwargs):
    return args


def fit_before_split_cases(x, y, x_test, y_test):
    optb = OptimalBinning(monotonic_trend="ascending")
    optb.fit(x, y)  # xpd: binning-before-split
    x_tr, x_te, y_tr, y_te = train_test_split(x, y)

    optb_test = OptimalBinning(monotonic_trend="descending")
    optb_test.fit(x_test, y_test)  # xpd: binning-before-split
    return x_tr, x_te, y_tr, y_te


def invalid_monotonic_trend_cases():
    b1 = OptimalBinning(monotonic_trend="increasing")  # xpd: invalid-monotonic-trend
    b2 = ContinuousOptimalBinning(monotonic_trend="decreasing")  # xpd: invalid-monotonic-trend
    b3 = optbinning.OptimalBinning(monotonic_trend=1)  # xpd: invalid-monotonic-trend
    return b1, b2, b3


def user_splits_fixed_cases():
    b1 = OptimalBinning(user_splits_fixed=[True, False])  # xpd: user-splits-fixed-without-user-splits
    b2 = ContinuousOptimalBinning(user_splits=None, user_splits_fixed=[True])  # xpd: user-splits-fixed-without-user-splits
    return b1, b2


def invalid_bin_size_cases():
    b1 = OptimalBinning(min_bin_size=0.6)  # xpd: invalid-bin-size
    b2 = OptimalBinning(min_prebin_size=5)  # xpd: invalid-bin-size
    b3 = BinningProcess(["x0", "x1"], max_bin_size=1.5)  # xpd: invalid-bin-size
    return b1, b2, b3


def continuous_woe_cases(x_train, y_train, x_val):
    coptb = ContinuousOptimalBinning(monotonic_trend="ascending")
    coptb.fit(x_train, y_train)
    z1 = coptb.transform(x_val, metric="woe")  # xpd: continuous-binning-woe-metric
    z2 = ContinuousOptimalBinning().fit_transform(x_train, y_train, metric="woe")  # xpd: continuous-binning-woe-metric
    return z1, z2


def scorecard_scaling_cases(bp, clf):
    s1 = Scorecard(binning_process=bp, estimator=clf, scaling_method="pd_odds", scaling_method_params={"pdo": 20, "odds": 50, "scorecard_points": 600})  # xpd: scorecard-scaling-config
    s2 = Scorecard(binning_process=bp, estimator=clf, scaling_method="pdo_odds")  # xpd: scorecard-scaling-config
    s3 = Scorecard(binning_process=bp, estimator=clf, rounding=True)  # xpd: scorecard-scaling-config
    return s1, s2, s3
