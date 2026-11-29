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


def manual_loop(X, y, splitter, trial):
    models = []
    for tr, te in splitter.split(X, y):  # xpd: xgboost-manual-cv-loop
        dtr = xgb.DMatrix(X[tr], label=y[tr])
        dva = xgb.DMatrix(X[te], label=y[te])
        models.append(xgb.train({"objective": "reg:squarederror"}, dtr, evals=[(dva, "val")]))
    for step, (tr, te) in enumerate(splitter.split(X, y)):
        dtr = xgb.DMatrix(X[tr], label=y[tr])
        dva = xgb.DMatrix(X[te], label=y[te])
        xgb.train({"objective": "reg:squarederror"}, dtr, evals=[(dva, "val")])
        trial.report(0.0, step)
        if trial.should_prune():
            break
    return models
