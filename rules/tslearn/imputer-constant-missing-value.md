`TimeSeriesImputer.__init__` sets `value: Optional[float] = math.nan`. When `method="constant"` is selected without an explicit `value`, `numpy.where(numpy.isnan(ts), self.value, ts)` replaces every `NaN` with `NaN`, leaving missing entries un-imputed.

```diff lang="python"
-imp = TimeSeriesImputer(method="constant")
+imp = TimeSeriesImputer(method="constant", value=0.0)
```

## What the rule reports

`TimeSeriesImputer("constant")` or `TimeSeriesImputer(method="constant")` calls that omit `value=`.

## How to fix it

Pass a finite fill value such as `value=0.0`, or switch `method` to `"mean"`, `"median"`, `"ffill"`, `"bfill"`, or `"linear"`.
