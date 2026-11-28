"""Positive and negative samples for model-selection scikit-learn rules."""

from sklearn.impute import SimpleImputer
from sklearn.linear_model import LogisticRegression
from sklearn.metrics import make_scorer, mean_absolute_error, mean_squared_error
from sklearn.model_selection import TunedThresholdClassifierCV
from sklearn.neighbors import KNeighborsRegressor
from sklearn.pipeline import Pipeline, make_pipeline
from sklearn.preprocessing import RobustScaler, StandardScaler
from sklearn.svm import SVR


def asymmetric_loss(y_true, y_pred):
    diffs = [p - t for t, p in zip(y_true, y_pred, strict=True)]
    return sum(5.0 * d if d > 0 else -d for d in diffs) / max(len(diffs), 1)


def scorers():
    bad_mae = make_scorer(mean_absolute_error)  # xpd: make-scorer-loss-direction
    bad_mse = make_scorer(score_func=mean_squared_error)  # xpd: make-scorer-loss-direction
    bad_custom = make_scorer(asymmetric_loss)  # xpd: make-scorer-loss-direction
    good_mae = make_scorer(mean_absolute_error, greater_is_better=False)
    good_custom = make_scorer(asymmetric_loss, greater_is_better=False)
    return bad_mae, bad_mse, bad_custom, good_mae, good_custom


def thresholds(X_cal, y_cal):
    clf = LogisticRegression()
    bad = TunedThresholdClassifierCV(clf, cv="prefit", scoring="f1")  # xpd: tuned-threshold-prefit-refit
    good_prefit = TunedThresholdClassifierCV(clf, cv="prefit", refit=False, scoring="f1")
    good_cv = TunedThresholdClassifierCV(clf, cv=5, scoring="f1")
    return bad, good_prefit, good_cv, X_cal, y_cal


def pipelines():
    bad_svr = make_pipeline(SimpleImputer(), SVR())  # xpd: unscaled-pipeline-estimator
    bad_knn = Pipeline([("impute", SimpleImputer()), ("knn", KNeighborsRegressor())])  # xpd: unscaled-pipeline-estimator
    good_svr = make_pipeline(SimpleImputer(), StandardScaler(), SVR())
    good_knn = Pipeline([("impute", SimpleImputer()), ("scale", RobustScaler()), ("knn", KNeighborsRegressor())])
    return bad_svr, bad_knn, good_svr, good_knn
