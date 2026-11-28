`MetricsSummaryDisplay.frame(verbose_name=True, flat_index=True)` raises `ValueError("verbose_name=True is incompatible with flat_index=True.")` in skore.

```diff lang="python"
-df = report.metrics.summarize().frame(verbose_name=True, flat_index=True)
+df = report.metrics.summarize().frame(verbose_name=False, flat_index=True)
```

## What the rule reports

Calls to `.frame(...)` passing both `verbose_name=True` and `flat_index=True`.

## How to fix it

Set `flat_index=False` to keep human-readable metric names, or set `verbose_name=False` when flattening the index.
