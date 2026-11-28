"""Positive and negative samples for Feature-engine pack rules."""

from feature_engine.encoding import DecisionTreeEncoder
from feature_engine.outliers import ArbitraryOutlierCapper, OutlierTrimmer, Winsorizer
from feature_engine.selection import SmartCorrelatedSelection
from feature_engine.timeseries.forecasting import LagFeatures, WindowFeatures


def outliers_and_encoding():
    bad_win = Winsorizer(capping_method="quantiles", fold=1.5)  # xpd: quantiles-capping-invalid-fold
    bad_trim = OutlierTrimmer(capping_method="quantiles", fold=0.5)  # xpd: quantiles-capping-invalid-fold
    bad_trim_hi = OutlierTrimmer(capping_method="quantiles", fold=0.25)  # xpd: quantiles-capping-invalid-fold
    bad_arb_empty = ArbitraryOutlierCapper()  # xpd: arbitrary-outlier-capper-empty
    bad_arb_none = ArbitraryOutlierCapper(max_capping_dict=None, min_capping_dict={})  # xpd: arbitrary-outlier-capper-empty
    bad_dte = DecisionTreeEncoder(unseen="encode")  # xpd: decision-tree-encoder-unseen-no-fill
    bad_dte_none = DecisionTreeEncoder(unseen="encode", fill_value=None)  # xpd: decision-tree-encoder-unseen-no-fill

    good_win = Winsorizer(capping_method="quantiles", fold=0.05)
    good_win_edge = Winsorizer(capping_method="quantiles", fold=0.20)
    good_win_auto = Winsorizer(capping_method="quantiles", fold="auto")
    good_iqr = Winsorizer(capping_method="iqr", fold=1.5)
    good_arb = ArbitraryOutlierCapper(max_capping_dict={"age": 100})
    good_dte = DecisionTreeEncoder(unseen="encode", fill_value=0.0)
    good_dte_ign = DecisionTreeEncoder(unseen="ignore")
    return (
        bad_win,
        bad_trim,
        bad_trim_hi,
        bad_arb_empty,
        bad_arb_none,
        bad_dte,
        bad_dte_none,
        good_win,
        good_win_edge,
        good_win_auto,
        good_iqr,
        good_arb,
        good_dte,
        good_dte_ign,
    )


def selection_and_forecasting(est):
    bad_sc_def = SmartCorrelatedSelection(missing_values="raise")  # xpd: smart-corr-missing-values-raise
    bad_sc_exp = SmartCorrelatedSelection(selection_method="missing_values", missing_values="raise")  # xpd: smart-corr-missing-values-raise
    bad_sc_est = SmartCorrelatedSelection(selection_method="model_performance")  # xpd: smart-corr-model-performance-no-estimator
    bad_lag_zero = LagFeatures(variables=["sales"], periods=0)  # xpd: forecasting-nonpositive-periods
    bad_lag_list = LagFeatures(variables=["sales"], periods=[0, 7])  # xpd: forecasting-nonpositive-periods
    bad_win_neg = WindowFeatures(variables=["sales"], window=7, periods=-1)  # xpd: forecasting-nonpositive-periods

    good_sc_def = SmartCorrelatedSelection()
    good_sc_var = SmartCorrelatedSelection(selection_method="variance", missing_values="raise")
    good_sc_est = SmartCorrelatedSelection(selection_method="model_performance", estimator=est)
    good_lag = LagFeatures(variables=["sales"], periods=[1, 7])
    good_win = WindowFeatures(variables=["sales"], window=7, periods=1)
    return (
        bad_sc_def,
        bad_sc_exp,
        bad_sc_est,
        bad_lag_zero,
        bad_lag_list,
        bad_win_neg,
        good_sc_def,
        good_sc_var,
        good_sc_est,
        good_lag,
        good_win,
    )
