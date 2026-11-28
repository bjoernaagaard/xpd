Optuna rejects combining `log=True` with `step=` on `suggest_float` and rejects any `step != 1` with `log=True` on `suggest_int`.

```diff lang="python"
-n_trees = trial.suggest_int("n_estimators", 20, 400, step=10, log=True)
+n_trees = trial.suggest_int("n_estimators", 20, 400, log=True)
```

## What the rule reports

Calls to `suggest_float(..., step=..., log=True)` with a non-`None` step, and calls to `suggest_int(..., step=..., log=True)` where `step` is neither `None` nor `1`.

## How to fix it

Remove `step=` when sampling on a log scale, or remove `log=True` when sampling on a uniform discrete grid.
