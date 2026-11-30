`ContinuousOptimalBinning` bins predictors against a continuous target and supports `metric="mean"`, `"indices"`, or `"bins"`. Passing binary-target `metric="woe"` raises `ValueError`.

```diff lang="python"
-x_binned = coptb.transform(x_val, metric="woe")
+x_binned = coptb.transform(x_val, metric="mean")
```

## What the rule reports

Calls to `.transform(..., metric="woe")` or `.fit_transform(..., metric="woe")` (or `"event_rate"` / `"mean_woe"`) on `ContinuousOptimalBinning`, `ContinuousOptimalPWBinning`, or `ContinuousOptimalBinning2D`.

## How to fix it

Pass `metric="mean"`, `metric="indices"`, or `metric="bins"` (or omit `metric` to use the `"mean"` default).
