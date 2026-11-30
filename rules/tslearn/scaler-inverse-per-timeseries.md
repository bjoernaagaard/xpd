`TimeSeriesScalerMinMax` and `TimeSeriesScalerMeanVariance` default to `per_timeseries=True`, which rescales each curve independently without storing fitted dataset statistics. Calling `inverse_transform()` on such a scaler always raises `RuntimeError("Cannot inverse per timeseries scaling.")`.

```diff lang="python"
-scaler = TimeSeriesScalerMeanVariance().fit(X_train)
+scaler = TimeSeriesScalerMeanVariance(per_timeseries=False).fit(X_train)
 restored = scaler.inverse_transform(scaled)
```

## What the rule reports

Calls to `.inverse_transform(...)` on a `TimeSeriesScalerMinMax` or `TimeSeriesScalerMeanVariance` constructed with `per_timeseries=True` or omitting `per_timeseries`.

## How to fix it

Construct the scaler with `per_timeseries=False` so it learns and stores dataset-level scaling parameters during `fit()` that `inverse_transform()` can invert.
