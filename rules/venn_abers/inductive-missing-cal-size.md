Inductive Venn-Abers (`inductive=True`, the default on `VennAbersCalibrator` and `VennAbersRegressor`) splits training data into proper-training and calibration sets and requires either `cal_size` or `train_proper_size`. When both are `None` on an unfitted estimator, `fit()` raises `Exception: For Inductive Venn-ABERS please provide either calibration or proper train set size`.

```diff lang="python"
-va = VennAbersCalibrator(estimator=clf, inductive=True, random_state=0)
+va = VennAbersCalibrator(estimator=clf, inductive=True, cal_size=0.2, random_state=0)
```

## What the rule reports

Calls to `VennAbersCalibrator`, `VennAbersMultiClass`, or `VennAbersRegressor` passing an `estimator` in inductive mode without `cal_size` or `train_proper_size`.

## How to fix it

Pass `cal_size=0.2` (or `train_proper_size=0.8`), or switch to Cross Venn-Abers with `inductive=False, n_splits=5`.
