"""Positive and negative samples for prefit-before-cross-validation and scaler-fit-before-split."""

from sklearn.linear_model import LogisticRegression
from sklearn.model_selection import cross_val_score, train_test_split
from sklearn.pipeline import make_pipeline
from sklearn.preprocessing import StandardScaler


def prefit_scaler_before_split_and_cv(X, y):
    scaler = StandardScaler()
    scaler.fit(X)  # xpd: scaler-fit-before-split
    X_train, X_test, y_train, y_test = train_test_split(X, y, test_size=0.2, random_state=0)

    scaled_for_cv = scaler.fit_transform(X)  # xpd: prefit-before-cross-validation
    scores = cross_val_score(LogisticRegression(), scaled_for_cv, y, cv=3)
    return X_train, X_test, y_train, y_test, scores


def pipeline_inside_split_and_cv(X, y):
    X_train, X_test, y_train, y_test = train_test_split(X, y, test_size=0.2, random_state=0)
    scaler = StandardScaler().fit(X_train)
    X_train_scaled = scaler.transform(X_train)
    X_test_scaled = scaler.transform(X_test)
    scores = cross_val_score(
        make_pipeline(StandardScaler(), LogisticRegression()),
        X,
        y,
        cv=3,
    )
    return X_train_scaled, X_test_scaled, y_train, y_test, scores
