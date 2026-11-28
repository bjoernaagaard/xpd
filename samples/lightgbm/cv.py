"""Positive and negative samples for LightGBM CV regression rules."""

import lightgbm as lgb


def run_cv(train_set, folds):
    bad = lgb.cv({"objective": "regression"}, train_set, num_boost_round=10)  # xpd: cv-regression-stratified
    bad_huber = lgb.cv(params={"objective": "huber"}, train_set=train_set, num_boost_round=10)  # xpd: cv-regression-stratified
    good = lgb.cv({"objective": "regression"}, train_set, num_boost_round=10, stratified=False)
    good_folds = lgb.cv({"objective": "regression"}, train_set, num_boost_round=10, folds=folds)
    good_cls = lgb.cv({"objective": "binary"}, train_set, num_boost_round=10)
    return bad, bad_huber, good, good_folds, good_cls
