`coreforecast.scalers.LocalRobustScaler` supports only `scale="iqr"` and `scale="mad"`. Passing any other string silently selects `"mad"` without raising an error.

```diff lang="python"
-scaler = LocalRobustScaler(scale="std")
+scaler = LocalRobustScaler(scale="iqr")
```

## What the rule reports

Calls to `coreforecast.scalers.LocalRobustScaler` whose `scale` argument is a string literal other than `"iqr"` or `"mad"`.

## How to fix it

Pass `scale="iqr"` for interquartile-range scaling or `scale="mad"` for median absolute deviation scaling.
