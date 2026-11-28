`coreforecast.scalers.LocalBoxCoxScaler(method="guerrero")` raises `ValueError` unless `season_length` is set to a positive integer.

```diff lang="python"
-scaler = LocalBoxCoxScaler(method="guerrero")
+scaler = LocalBoxCoxScaler(method="guerrero", season_length=24)
```

## What the rule reports

Calls to `LocalBoxCoxScaler` with `method="guerrero"` that omit `season_length`, pass `season_length=None`, or pass a non-positive integer literal.

## How to fix it

Pass the series seasonal period as a positive `season_length`, or switch to `method="loglik"` when every value is strictly positive.
