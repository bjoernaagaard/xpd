Unlike `TimeSeriesKMeans` and `KNeighborsTimeSeries`, `TimeSeriesDBSCAN` requires non-negative distances for `eps`-radius neighborhoods and raises `ValueError` when `metric="softdtw"` is passed. Use `metric="softdtw_normalized"` instead.

```diff lang="python"
-db = TimeSeriesDBSCAN(eps=2.0, min_ts=3, metric="softdtw")
+db = TimeSeriesDBSCAN(eps=2.0, min_ts=3, metric="softdtw_normalized")
```

## What the rule reports

`TimeSeriesDBSCAN(...)` calls passing `metric="softdtw"`.

## How to fix it

Replace `metric="softdtw"` with `metric="softdtw_normalized"` (or another supported metric: `"dtw"`, `"ctw"`, `"frechet"`, `"euclidean"`, or `"precomputed"`).
