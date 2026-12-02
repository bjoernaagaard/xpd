"""Positive and negative samples for MAPIE ACI infinite-bounds rule."""

from mapie.regression import TimeSeriesRegressor
from mapie.subsample import BlockBootstrap
from sklearn.linear_model import Ridge


def bad_aci(X_train, y_train, X_step, y_step):  # xpd: look-alike-definition
    cv = BlockBootstrap(n_resamplings=20, n_blocks=8, random_state=0)
    model = TimeSeriesRegressor(estimator=Ridge(), method="aci", cv=cv, random_state=0).fit(X_train, y_train)
    _, intervals = model.predict(X_step, confidence_level=0.9, ensemble=True)  # xpd: aci-without-infinite-bounds
    model.adapt_conformal_inference(X_step, y_step, gamma=0.05)
    return intervals


def good_aci(X_train, y_train, X_step, y_step):
    cv = BlockBootstrap(n_resamplings=20, n_blocks=8, random_state=0)
    model = TimeSeriesRegressor(estimator=Ridge(), method="aci", cv=cv, random_state=0).fit(X_train, y_train)
    _, intervals = model.predict(X_step, confidence_level=0.9, ensemble=True, allow_infinite_bounds=True)
    model.adapt_conformal_inference(X_step, y_step, gamma=0.05)
    return intervals
