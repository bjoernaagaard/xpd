Unlike `metrics.summarize(data_source="both")`, `report.metrics.confusion_matrix(data_source="both")` raises `ValueError("data_source='both' is not supported for confusion_matrix.")`.

```diff lang="python"
-cm = report.metrics.confusion_matrix(data_source="both")
+cm = report.metrics.confusion_matrix(data_source="test")
```

## What the rule reports

Calls to `.confusion_matrix(...)` passing `data_source="both"`.

## How to fix it

Pass `data_source="test"` (the default) or `data_source="train"`.
