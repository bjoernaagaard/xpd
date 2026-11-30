"""Positive samples covering every rule in the venn_abers pack."""

import venn_abers
from venn_abers import (
    VennAbers,
    VennAbersCalibrator,
    VennAbersCV,
    VennAbersMultiClass,
    VennAbersRegressor,
    calc_p0p1,
)


def calibrate_on_training_rows_cases(p_train, y_train, p_test):
    va = VennAbers()
    va.fit(p_train, y_train)  # xpd: venn-abers-on-training-rows

    manual = VennAbersCalibrator()
    p1 = manual.predict_proba(p_cal=p_train, y_cal=y_train, p_test=p_test)  # xpd: venn-abers-on-training-rows
    p0, p1_vec, c = calc_p0p1(p_train, y_train)  # xpd: venn-abers-on-training-rows
    return p1, p0, p1_vec, c


def cross_missing_n_splits_cases(clf, reg):
    c1 = VennAbersCalibrator(estimator=clf, inductive=False, random_state=0)  # xpd: cross-missing-n-splits
    c2 = VennAbersMultiClass(estimator=clf, inductive=False, random_state=0)  # xpd: cross-missing-n-splits
    c3 = VennAbersCV(estimator=clf, inductive=False)  # xpd: cross-missing-n-splits
    c4 = VennAbersRegressor(estimator=reg, inductive=False, random_state=0)  # xpd: cross-missing-n-splits
    return c1, c2, c3, c4


def inductive_missing_cal_size_cases(clf, reg):
    i1 = VennAbersCalibrator(estimator=clf, inductive=True, random_state=0)  # xpd: inductive-missing-cal-size
    i2 = VennAbersMultiClass(estimator=clf, inductive=True, random_state=0)  # xpd: inductive-missing-cal-size
    i3 = venn_abers.VennAbersRegressor(estimator=reg, random_state=0)  # xpd: inductive-missing-cal-size
    return i1, i2, i3


def stratify_without_shuffle_cases(clf, y_train):
    s1 = VennAbersCalibrator(estimator=clf, inductive=True, cal_size=0.2, shuffle=False, stratify=y_train)  # xpd: stratify-without-shuffle
    s2 = VennAbersCV(estimator=clf, inductive=True, cal_size=0.2, stratify=y_train)  # xpd: stratify-without-shuffle
    s3 = VennAbersMultiClass(estimator=clf, inductive=True, cal_size=0.2, stratify=y_train)  # xpd: stratify-without-shuffle
    return s1, s2, s3


def unseeded_calibration_split_cases(clf, reg):
    u1 = VennAbersCalibrator(estimator=clf, inductive=True, cal_size=0.2)  # xpd: unseeded-calibration-split
    u2 = VennAbersRegressor(estimator=reg, inductive=False, n_splits=5, random_state=None)  # xpd: unseeded-calibration-split
    u3 = VennAbersCV(estimator=clf, inductive=True, cal_size=0.2, shuffle=True)  # xpd: unseeded-calibration-split
    return u1, u2, u3
