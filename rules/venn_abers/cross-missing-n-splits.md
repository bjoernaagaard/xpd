`VennAbersCalibrator`, `VennAbersMultiClass`, `VennAbersCV`, and `VennAbersRegressor` default `n_splits=None` even though Cross Venn-Abers (`inductive=False`) requires `n_splits` to be set. Omitting `n_splits` raises `Exception: For Cross Venn-ABERS please provide n_splits` (or `TypeError` in `VennAbersCV`) during `fit()`.

```diff lang="python"
-va = VennAbersCalibrator(estimator=clf, inductive=False, random_state=0)
+va = VennAbersCalibrator(estimator=clf, inductive=False, n_splits=5, random_state=0)
```

## What the rule reports

Calls to `VennAbersCalibrator`, `VennAbersMultiClass`, `VennAbersCV`, or `VennAbersRegressor` with `inductive=False` and `n_splits` omitted or `None`.

## How to fix it

Pass an integer `n_splits >= 2` (for example `n_splits=5`).
