"""Positive and negative samples for LightGBM CV regression rules."""

import lightgbm as lgb


def run_cv(train_set, folds):
    bad = lgb.cv({"objective": "regression"}, train_set, num_boost_round=10)  # xpd: cv-regression-stratified
    bad_huber = lgb.cv(params={"objective": "huber"}, train_set=train_set, num_boost_round=10)  # xpd: cv-regression-stratified
    good = lgb.cv({"objective": "regression"}, train_set, num_boost_round=10, stratified=False)
    good_folds = lgb.cv({"objective": "regression"}, train_set, num_boost_round=10, folds=folds)
    good_cls = lgb.cv({"objective": "binary"}, train_set, num_boost_round=10)
    return bad, bad_huber, good, good_folds, good_cls


def manual_loop(X, y, splitter, trial):
    models = []
    for tr, te in splitter.split(X, y):  # xpd: lightgbm-manual-cv-loop
        dtr = lgb.Dataset(X[tr], label=y[tr])
        dva = lgb.Dataset(X[te], label=y[te], reference=dtr)
        models.append(lgb.train({"objective": "regression"}, dtr, valid_sets=[dva]))
    for step, (tr, te) in enumerate(splitter.split(X, y)):
        dtr = lgb.Dataset(X[tr], label=y[tr])
        dva = lgb.Dataset(X[te], label=y[te], reference=dtr)
        lgb.train({"objective": "regression"}, dtr, valid_sets=[dva])
        trial.report(0.0, step)
        if trial.should_prune():
            break
    return models
