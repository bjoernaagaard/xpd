"""Positive and negative samples for quantile-forest pack rules."""

import quantile_forest
from quantile_forest import ExtraTreesQuantileRegressor, RandomForestQuantileRegressor


def forests(X, y):
    bad_rf_oob = RandomForestQuantileRegressor(bootstrap=False, oob_score=True, random_state=0)  # xpd: oob-without-bootstrap
    bad_et_oob = ExtraTreesQuantileRegressor(oob_score=True, random_state=0)  # xpd: oob-without-bootstrap
    bad_mono_none = RandomForestQuantileRegressor(monotonic_cst=[1, 0], max_samples_leaf=None, random_state=0)  # xpd: monotonic-cst-multi-samples-leaf
    bad_mono_five = ExtraTreesQuantileRegressor(monotonic_cst=[1, 0], max_samples_leaf=5, random_state=0)  # xpd: monotonic-cst-multi-samples-leaf
    bad_def_q = RandomForestQuantileRegressor(default_quantiles=50, random_state=0)  # xpd: quantile-out-of-range
    bad_unseeded = RandomForestQuantileRegressor(n_estimators=100)  # xpd: unseeded-quantile-forest
    bad_et_unseeded = quantile_forest.ExtraTreesQuantileRegressor()  # xpd: unseeded-quantile-forest

    good_rf = RandomForestQuantileRegressor(bootstrap=True, oob_score=True, random_state=0)
    good_et = ExtraTreesQuantileRegressor(bootstrap=True, oob_score=True, random_state=0)
    good_mono = RandomForestQuantileRegressor(monotonic_cst=[1, 0], max_samples_leaf=1, random_state=0)
    good_q_def = RandomForestQuantileRegressor(default_quantiles=[0.0, 0.5, 1.0], random_state=0)

    bad_pred_pct = good_rf.predict(X, quantiles=[10, 50, 90])  # xpd: quantile-out-of-range
    bad_pred_neg = good_rf.predict(X, quantiles=-0.1)  # xpd: quantile-out-of-range
    bad_score_hi = good_rf.score(X, y, quantiles=1.5)  # xpd: quantile-out-of-range

    good_pred = good_rf.predict(X, quantiles=[0.05, 0.5, 0.95])
    good_pred_mean = good_rf.predict(X, quantiles="mean")
    good_score = good_rf.score(X, y, quantiles=0.5)
    return (
        bad_rf_oob,
        bad_et_oob,
        bad_mono_none,
        bad_mono_five,
        bad_def_q,
        bad_unseeded,
        bad_et_unseeded,
        good_et,
        good_mono,
        good_q_def,
        bad_pred_pct,
        bad_pred_neg,
        bad_score_hi,
        good_pred,
        good_pred_mean,
        good_score,
    )
