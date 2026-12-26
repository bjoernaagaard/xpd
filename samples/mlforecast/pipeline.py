"""Positive and negative samples for MLForecast pack rules."""

import numpy as np
from mlforecast import MLForecast
from mlforecast.target_transforms import GlobalSklearnTransformer, LocalRobustScaler
from mlforecast.utils import PredictionIntervals
from sklearn.linear_model import Ridge
from sklearn.pipeline import make_pipeline
from sklearn.preprocessing import FunctionTransformer, StandardScaler


def intervals(train):
    fcst = MLForecast(models=[Ridge()], freq="D", lags=[1, 7])
    fcst.fit(train)
    bad = fcst.predict(h=7, level=[95])  # xpd: intervals-without-calibration
    fcst.fit(train, prediction_intervals=PredictionIntervals(n_windows=2, h=7))
    return bad, fcst.predict(h=7, level=[95])


def target_scalers():
    bad = LocalRobustScaler(scale="std")  # xpd: target-robust-invalid-scale
    good_iqr = LocalRobustScaler(scale="iqr")
    good_mad = LocalRobustScaler("mad")
    bad_global = GlobalSklearnTransformer(FunctionTransformer(np.log1p))  # xpd: global-target-without-inverse
    bad_global_kw = GlobalSklearnTransformer(transformer=FunctionTransformer(func=np.log1p, inverse_func=None))  # xpd: global-target-without-inverse
    bad_global_unknown = GlobalSklearnTransformer(FunctionTransformer(np.cbrt))  # xpd: global-target-without-inverse
    good_global = GlobalSklearnTransformer(FunctionTransformer(np.log1p, inverse_func=np.expm1))
    good_global_scaler = GlobalSklearnTransformer(StandardScaler())
    return bad, good_iqr, good_mad, bad_global, bad_global_kw, bad_global_unknown, good_global, good_global_scaler


def weighted_pipeline(train):
    mlf_pipe = MLForecast(
        models={"pipe": make_pipeline(StandardScaler(), Ridge())},
        freq="D",
        lags=[1, 7],
    )
    mlf_pipe.fit(train, weight_col="sample_w")  # xpd: weight-col-on-pipeline
    mlf_pipe.cross_validation(train, n_windows=2, h=7, weight_col="sample_w")  # xpd: weight-col-on-pipeline
    mlf_ridge = MLForecast(models={"ridge": Ridge()}, freq="D", lags=[1, 7])
    mlf_ridge.fit(train, weight_col="sample_w")
    return mlf_pipe, mlf_ridge
