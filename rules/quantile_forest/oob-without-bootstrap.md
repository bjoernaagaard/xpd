Out-of-bag scoring requires bootstrapped trees, and `ExtraTreesQuantileRegressor` defaults to `bootstrap=False`, so enabling `oob_score` without `bootstrap=True` raises `ValueError("Out of bag estimation only available if bootstrap=True")`.

```diff lang="python"
-reg = ExtraTreesQuantileRegressor(oob_score=True, random_state=0)
+reg = ExtraTreesQuantileRegressor(bootstrap=True, oob_score=True, random_state=0)
```

## What the rule reports

Calls to `RandomForestQuantileRegressor` with `bootstrap=False` and `oob_score` enabled, and calls to `ExtraTreesQuantileRegressor` with `oob_score` enabled without `bootstrap=True`.

## How to fix it

Pass `bootstrap=True` whenever `oob_score` is enabled, or leave `oob_score=False`.
