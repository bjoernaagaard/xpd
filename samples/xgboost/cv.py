"""Positive and negative samples for XGBoost time-series CV rules."""

import xgboost as xgb
from sklearn.model_selection import TimeSeriesSplit


def run_cv(dtrain, X):
    splitter = TimeSeriesSplit(n_splits=3)
    bad = xgb.cv({"objective": "reg:squarederror"}, dtrain, num_boost_round=10, nfold=3)  # xpd: cv-shuffled-time-series
    good_folds = xgb.cv(
        {"objective": "reg:squarederror"},
        dtrain,
        num_boost_round=10,
        folds=list(splitter.split(X)),
    )
    good_ordered = xgb.cv(
        {"objective": "reg:squarederror"},
        dtrain,
        num_boost_round=10,
        nfold=3,
        shuffle=False,
    )
    return bad, good_folds, good_ordered
