"""Negative sample for MLForecast weight_col with scikit-learn metadata routing enabled."""

import sklearn
from mlforecast import MLForecast
from sklearn.linear_model import Ridge
from sklearn.pipeline import Pipeline
from sklearn.preprocessing import StandardScaler


def routed_weighted_pipeline(train):
    with sklearn.config_context(enable_metadata_routing=True):
        pipe = Pipeline([
            ("scale", StandardScaler().set_fit_request(sample_weight=False)),
            ("ridge", Ridge().set_fit_request(sample_weight=True)),
        ])
        mlf = MLForecast(models={"pipe": pipe}, freq="D", lags=[1, 7])
        mlf.fit(train, weight_col="sample_w")
    return mlf
