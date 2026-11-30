`ExplainableBoostingClassifier` and `ExplainableBoostingRegressor` default to `random_state=42`. Explicitly passing `random_state=None` turns off deterministic bagging and internal validation splits, making cross-fold comparisons non-reproducible. (Differentially private `DPExplainableBoosting*` estimators are excluded because they require `random_state=None` for privacy.)

```diff lang="python"
-ebm = ExplainableBoostingRegressor(random_state=None)
+ebm = ExplainableBoostingRegressor(random_state=0)
```

## What the rule reports

Calls to `ExplainableBoostingClassifier(..., random_state=None)` or `ExplainableBoostingRegressor(..., random_state=None)`.

## How to fix it

Pass an explicit integer seed (such as `random_state=0` or `random_state=42`) or omit `random_state`.
