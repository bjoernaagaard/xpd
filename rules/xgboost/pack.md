# XGBoost

The XGBoost pack checks native Booster and scikit-learn estimator code against [XGBoost 3.4](https://xgboost.readthedocs.io/en/stable/python/python_api.html) on files that import `xgboost`. Safe and unsafe autofixes cover `ineffective-max-quantile-batches` and simple `removed-gpu-hist` rewrites.

## Version migrations

- removed-fit-keywords
- removed-gpu-hist
- ineffective-max-quantile-batches

## Training and evaluation

- quantile-eval-without-train-ref
- reused-early-stopping-callback
- early-stop-on-test
- cv-shuffled-time-series
- xgboost-manual-cv-loop
- sample-weight-without-eval-weight

## Prediction

- native-predict-after-early-stopping
- dmatrix-rebuilt-for-predict
