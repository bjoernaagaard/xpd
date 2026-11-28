`GeneralizedLinearRegressor` and `GeneralizedLinearRegressorCV` raise `ValueError("scale_predictors=True is not supported when fit_intercept=False.")` during `fit` because internal standardization centers predictors around the intercept.

```diff lang="python"
-glm = GeneralizedLinearRegressor(scale_predictors=True, fit_intercept=False)
+glm = GeneralizedLinearRegressor(scale_predictors=True, fit_intercept=True)
```

## What the rule reports

Calls to `GeneralizedLinearRegressor` or `GeneralizedLinearRegressorCV` combining `scale_predictors=True` with `fit_intercept=False`.

## How to fix it

Keep `fit_intercept=True` when enabling `scale_predictors=True`, or disable `scale_predictors` and scale predictors explicitly before fitting.
