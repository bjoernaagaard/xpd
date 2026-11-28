"""Positive and negative samples for TransformedTargetRegressor sample_weight on a Pipeline."""

import numpy as np
from sklearn.compose import TransformedTargetRegressor
from sklearn.linear_model import Ridge
from sklearn.pipeline import Pipeline, make_pipeline
from sklearn.preprocessing import StandardScaler


def unweighted_vs_weighted_ttr(X, y, w):
    ttr_pipe = TransformedTargetRegressor(
        regressor=make_pipeline(StandardScaler(), Ridge()),
        func=np.log1p,
        inverse_func=np.expm1,
    )
    ttr_pipe.fit(X, y, sample_weight=w)  # xpd: transformed-target-pipeline-weight
    ttr_pipe.fit(X, y)
    ttr_bare = TransformedTargetRegressor(
        regressor=Ridge(),
        func=np.log1p,
        inverse_func=np.expm1,
    )
    ttr_bare.fit(X, y, sample_weight=w)
    direct = TransformedTargetRegressor(  # xpd: transformed-target-pipeline-weight
        regressor=Pipeline([("scale", StandardScaler()), ("model", Ridge())]),
        transformer=StandardScaler(),
    ).fit(X, y, sample_weight=w)
    return ttr_pipe, ttr_bare, direct
