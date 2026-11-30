`VennAbersCalibrator` and `VennAbersRegressor` default to `shuffle=True, random_state=None`, and `VennAbersCV`/`VennAbersMultiClass` shuffle whenever `shuffle=True`. Leaving `random_state` unset or `None` makes calibration splits and calibrated probabilities change across runs.

```diff lang="python"
-va = VennAbersCalibrator(estimator=clf, inductive=True, cal_size=0.2)
+va = VennAbersCalibrator(estimator=clf, inductive=True, cal_size=0.2, random_state=0)
```

## What the rule reports

Calls to `VennAbersCalibrator` or `VennAbersRegressor` with an `estimator` and default/true `shuffle` without a non-`None` `random_state`, or calls to `VennAbersCV` / `VennAbersMultiClass` with `shuffle=True` and missing/`None` `random_state`.

## How to fix it

Pass an explicit integer `random_state` (such as `random_state=0`), or set `shuffle=False` when preserving chronological order.
