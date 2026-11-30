"""Negative samples: valid Venn-Abers inductive, cross, and manual calibration."""

from venn_abers import (
    VennAbers,
    VennAbersCalibrator,
    VennAbersCV,
    VennAbersMultiClass,
    VennAbersRegressor,
    calc_p0p1,
    calc_probs,
)


def valid_manual_calibration(p_cal, y_cal, p_test):
    va = VennAbers()
    va.fit(p_cal, y_cal)
    p_prime, p0_p1 = va.predict_proba(p_test)

    manual = VennAbersCalibrator()
    p_manual = manual.predict_proba(p_cal=p_cal, y_cal=y_cal, p_test=p_test)

    p0, p1, c = calc_p0p1(p_cal, y_cal)
    p_raw, bounds = calc_probs(p0, p1, c, p_test)
    return p_prime, p0_p1, p_manual, p_raw, bounds


def valid_inductive_and_cross_calibrators(clf, reg, y_train, kwargs):
    ivap = VennAbersCalibrator(
        estimator=clf,
        inductive=True,
        cal_size=0.2,
        shuffle=True,
        stratify=y_train,
        random_state=0,
    )
    ivap_chrono = VennAbersCalibrator(
        estimator=clf,
        inductive=True,
        cal_size=0.2,
        shuffle=False,
    )
    cvap = VennAbersCalibrator(
        estimator=clf,
        inductive=False,
        n_splits=5,
        random_state=0,
    )
    cv_bin = VennAbersCV(
        estimator=clf,
        inductive=True,
        cal_size=0.2,
        shuffle=True,
        stratify=y_train,
        random_state=0,
    )
    mc = VennAbersMultiClass(
        estimator=clf,
        inductive=False,
        n_splits=5,
        shuffle=True,
        random_state=0,
    )
    reg_cal = VennAbersRegressor(
        estimator=reg,
        inductive=False,
        n_splits=5,
        random_state=0,
    )
    dyn = VennAbersCalibrator(estimator=clf, **kwargs)
    return ivap, ivap_chrono, cvap, cv_bin, mc, reg_cal, dyn
