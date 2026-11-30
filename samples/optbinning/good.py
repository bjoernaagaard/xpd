"""Negative samples: valid optbinning usage with split hygiene, valid trends, and Scorecard scaling."""

from optbinning import (
    BinningProcess,
    ContinuousOptimalBinning,
    MulticlassOptimalBinning,
    OptimalBinning,
    Scorecard,
)


def train_test_split(*args, **kwargs):
    return args


def valid_binary_and_continuous_binning(x, y, x_cont, y_cont):
    x_train, x_test, y_train, y_test = train_test_split(x, y, test_size=0.2, random_state=0)
    optb = OptimalBinning(
        monotonic_trend="ascending",
        min_prebin_size=0.05,
        min_bin_size=0.1,
        max_bin_size=0.5,
        user_splits=[1.0, 2.0],
        user_splits_fixed=[True, False],
    )
    optb.fit(x_train, y_train)
    x_test_woe = optb.transform(x_test, metric="woe")

    coptb = ContinuousOptimalBinning(monotonic_trend="auto_asc_desc", min_bin_size=0.05)
    coptb.fit(x_cont, y_cont)
    x_cont_mean = coptb.transform(x_cont, metric="mean")

    moptb = MulticlassOptimalBinning(monotonic_trend=["ascending", "descending"])
    return x_test_woe, x_cont_mean, moptb


def valid_scorecard(bp, clf, params):
    s1 = Scorecard(
        binning_process=bp,
        estimator=clf,
        scaling_method="pdo_odds",
        scaling_method_params={"pdo": 20, "odds": 50, "scorecard_points": 600},
        rounding=True,
    )
    s2 = Scorecard(
        binning_process=bp,
        estimator=clf,
        scaling_method="min_max",
        scaling_method_params={"min": 300, "max": 850},
    )
    s3 = Scorecard(binning_process=bp, estimator=clf, **params)
    bp2 = BinningProcess(["x0", "x1"], min_bin_size=0.05, max_bin_size=1.0)
    return s1, s2, s3, bp2
