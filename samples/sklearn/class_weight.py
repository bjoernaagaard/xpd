"""Positive and negative samples for class_weight probability scoring without calibration."""

from sklearn.calibration import CalibratedClassifierCV
from sklearn.linear_model import LogisticRegression
from sklearn.metrics import brier_score_loss, log_loss, roc_auc_score
from sklearn.model_selection import cross_val_score
from sklearn.pipeline import make_pipeline
from sklearn.preprocessing import StandardScaler


def uncalibrated_balanced_classifiers(X_train, y_train, X_val, y_val):
    clf = LogisticRegression(class_weight="balanced")
    clf.fit(X_train, y_train)
    log_loss(y_val, clf.predict_proba(X_val))  # xpd: class-weight-balanced-uncalibrated

    chained = LogisticRegression(class_weight={0: 1, 1: 10}).fit(X_train, y_train)
    brier_score_loss(  # xpd: class-weight-balanced-uncalibrated
        y_val, chained.predict_proba(X_val)[:, 1]
    )

    pipe = make_pipeline(StandardScaler(), LogisticRegression(class_weight="balanced"))
    pipe.fit(X_train, y_train)
    probs = pipe.predict_proba(X_val)  # xpd: class-weight-balanced-uncalibrated
    log_loss(y_val, probs)

    cross_val_score(  # xpd: class-weight-balanced-uncalibrated
        LogisticRegression(class_weight="balanced"),
        X_train,
        y_train,
        scoring="neg_log_loss",
    )


def calibrated_and_ranking_uses(X_train, y_train, X_val, y_val):
    calibrated = CalibratedClassifierCV(LogisticRegression(class_weight="balanced"), cv=5)
    calibrated.fit(X_train, y_train)
    log_loss(y_val, calibrated.predict_proba(X_val))

    cal_pipe = make_pipeline(
        StandardScaler(), CalibratedClassifierCV(LogisticRegression(class_weight="balanced"), cv=5)
    )
    cal_pipe.fit(X_train, y_train)
    brier_score_loss(y_val, cal_pipe.predict_proba(X_val)[:, 1])

    plain = LogisticRegression().fit(X_train, y_train)
    log_loss(y_val, plain.predict_proba(X_val))

    balanced_auc = LogisticRegression(class_weight="balanced").fit(X_train, y_train)
    roc_auc_score(y_val, balanced_auc.predict_proba(X_val)[:, 1])

    cross_val_score(
        CalibratedClassifierCV(LogisticRegression(class_weight="balanced"), cv=5),
        X_train,
        y_train,
        scoring="neg_log_loss",
    )
