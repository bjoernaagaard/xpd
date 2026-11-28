`SmartCorrelatedSelection` defaults to `selection_method="missing_values"` and raises `ValueError` if `missing_values="raise"` is passed alongside it, because the selector ranks correlated features by missingness.

```diff lang="python"
-sel = SmartCorrelatedSelection(selection_method="missing_values", missing_values="raise")
+sel = SmartCorrelatedSelection(selection_method="missing_values", missing_values="ignore")
```

## What the rule reports

Calls to `SmartCorrelatedSelection` with `missing_values="raise"` when `selection_method` is `"missing_values"` (or left at its default).

## How to fix it

Set `missing_values="ignore"`, or switch `selection_method` to `"variance"`, `"cardinality"`, `"model_performance"`, or `"corr_with_target"`.
