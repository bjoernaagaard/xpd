`ComparisonReport` and `skore.compare` require at least two reports and raise `ValueError("Expected at least 2 reports to compare")` when given an empty or single-element list or dict.

```diff lang="python"
-cmp = skore.compare([report_a])
+cmp = skore.compare([report_a, report_b])
```

## What the rule reports

Calls to `ComparisonReport` or `compare` with a literal list or dict containing fewer than two reports.

## How to fix it

Pass at least two `EstimatorReport` or `CrossValidationReport` instances, or inspect a single report directly without wrapping it in `ComparisonReport`.
