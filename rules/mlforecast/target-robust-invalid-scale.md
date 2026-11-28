`mlforecast.target_transforms.LocalRobustScaler` supports only `scale="iqr"` and `scale="mad"`. Any other string silently delegates to `"mad"` in CoreForecast without raising an error.

```diff lang="python"
-transform = LocalRobustScaler(scale="std")
+transform = LocalRobustScaler(scale="iqr")
```

## What the rule reports

Calls to `mlforecast.target_transforms.LocalRobustScaler` whose `scale` argument is a string literal other than `"iqr"` or `"mad"`.

## How to fix it

Pass `scale="iqr"` for interquartile-range scaling or `scale="mad"` for median absolute deviation scaling.
