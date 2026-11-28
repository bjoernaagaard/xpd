"""Positive and negative samples for CoreForecast pack rules."""

import numpy as np
from coreforecast.grouped_array import GroupedArray
from coreforecast.scalers import LocalBoxCoxScaler, LocalRobustScaler


def grouped_arrays(values):
    bad = GroupedArray(values, np.array([3, 10]))  # xpd: indptr-missing-zero
    good = GroupedArray(values, np.array([0, 3, 10]))
    return bad, good


def local_scalers():
    bad_scale = LocalRobustScaler(scale="std")  # xpd: local-robust-invalid-scale
    bad_pos = LocalRobustScaler("median")  # xpd: local-robust-invalid-scale
    ok_iqr = LocalRobustScaler(scale="iqr")
    ok_mad = LocalRobustScaler("mad")
    bad_guerrero = LocalBoxCoxScaler(method="guerrero")  # xpd: boxcox-guerrero-without-season-length
    bad_guerrero_zero = LocalBoxCoxScaler("guerrero", season_length=0)  # xpd: boxcox-guerrero-without-season-length
    ok_guerrero = LocalBoxCoxScaler(method="guerrero", season_length=24)
    ok_loglik = LocalBoxCoxScaler(method="loglik")
    return bad_scale, bad_pos, ok_iqr, ok_mad, bad_guerrero, bad_guerrero_zero, ok_guerrero, ok_loglik
