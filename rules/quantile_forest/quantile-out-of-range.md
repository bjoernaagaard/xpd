`quantile-forest` expects quantiles as probabilities in `[0, 1]` (or `"mean"`) and raises `ValueError("Quantiles must be in the range [0, 1]")` for percentages such as `50` or `[10, 50, 90]` or negative numbers.

```diff lang="python"
-preds = reg.predict(X_test, quantiles=[10, 50, 90])
+preds = reg.predict(X_test, quantiles=[0.1, 0.5, 0.9])
```

## What the rule reports

Calls to `RandomForestQuantileRegressor` / `ExtraTreesQuantileRegressor` with an out-of-range `default_quantiles` literal, and calls to `predict(..., quantiles=...)` or `score(..., quantiles=...)` with literal quantiles outside `[0, 1]`.

## How to fix it

Express quantiles as probabilities in `[0, 1]` (for example `0.05`, `0.5`, `0.95`) or pass `"mean"`.
