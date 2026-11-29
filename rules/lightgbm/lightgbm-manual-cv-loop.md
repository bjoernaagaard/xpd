A hand-rolled `for tr, te in splitter.split(...):` loop calling `lightgbm.train(...)` per fold reimplements cross-validation, rebuilds datasets manually, and makes per-fold early stopping and metric aggregation error-prone. Use `lightgbm.cv(..., folds=splitter)` (or `cross_validate` with `LGBMRegressor` / `LGBMClassifier`) instead.

```diff lang="python"
-for tr, te in splitter.split(X, y):
-    dtr = lgb.Dataset(X[tr], label=y[tr])
-    dva = lgb.Dataset(X[te], label=y[te], reference=dtr)
-    booster = lgb.train(params, dtr, valid_sets=[dva])
+history = lgb.cv(params, lgb.Dataset(X, label=y), folds=splitter, stratified=False)
```

## What the rule reports

The rule reports a `for` loop in a file that imports `lightgbm` when:

- the loop unpacks `(train_idx, test_idx)` from `$SPLITTER.split(...)` or `enumerate($SPLITTER.split(...))`,
- the body slices rows with the train index and calls `lightgbm.train(...)`, and
- the loop does not use Optuna pruning (`trial.report`, `trial.should_prune`, or `LightGBMPruningCallback`).

## How to fix it

Pass the splitter directly to `lightgbm.cv(params, dataset, folds=splitter, ...)` (remembering `stratified=False` for regression objectives), or wrap `LGBMRegressor` / `LGBMClassifier` in a scikit-learn `Pipeline` and evaluate with `cross_validate`.
