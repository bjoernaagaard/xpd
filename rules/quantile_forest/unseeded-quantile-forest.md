`RandomForestQuantileRegressor` and `ExtraTreesQuantileRegressor` randomize both tree splits and per-leaf sample selection (`max_samples_leaf`), so omitting `random_state` makes quantile intervals non-reproducible across runs.

```diff lang="python"
-reg = RandomForestQuantileRegressor(n_estimators=200)
+reg = RandomForestQuantileRegressor(n_estimators=200, random_state=0)
```

## What the rule reports

Calls to `RandomForestQuantileRegressor` or `ExtraTreesQuantileRegressor` outside test files that omit `random_state=`.

## How to fix it

Pass an explicit integer seed via `random_state=` (for example `random_state=0`).
