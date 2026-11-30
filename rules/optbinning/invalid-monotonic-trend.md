`optbinning` uses `"ascending"` and `"descending"` (plus `"auto"`, `"auto_heuristic"`, `"auto_asc_desc"`, `"concave"`, `"convex"`, `"peak"`, `"valley"`, `"peak_heuristic"`, `"valley_heuristic"`, or `None`) for `monotonic_trend`. Passing `"increasing"`, `"decreasing"`, `1`, `-1`, or `True` raises `ValueError` during `fit()`.

```diff lang="python"
-optb = OptimalBinning(monotonic_trend="increasing")
+optb = OptimalBinning(monotonic_trend="ascending")
```

## What the rule reports

Calls to `OptimalBinning`, `ContinuousOptimalBinning`, `MulticlassOptimalBinning`, `OptimalPWBinning`, `ContinuousOptimalPWBinning`, `OptimalBinningSketch`, or `SBOptimalBinning` passing a string, integer, or boolean literal outside the allowed `monotonic_trend` values.

## How to fix it

Replace `"increasing"` with `"ascending"`, `"decreasing"` with `"descending"`, or select another documented `optbinning` trend option.
