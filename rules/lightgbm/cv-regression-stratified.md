`lightgbm.cv` defaults to `stratified=True`. Passing a regression objective with continuous targets raises `ValueError: Supported target types are: ('binary', 'multiclass'). Got 'continuous' instead.`.

```diff lang="python"
-result = lgb.cv({"objective": "regression"}, train_set, num_boost_round=50)
+result = lgb.cv({"objective": "regression"}, train_set, num_boost_round=50, stratified=False)
```

## What the rule reports

Calls to `lightgbm.cv` whose parameter dictionary sets a regression objective (`regression`, `l1`, `l2`, `rmse`, `mae`, `huber`, `fair`, `poisson`, `quantile`, `mape`, `gamma`, or `tweedie`) without `stratified=False` or explicit `folds=`.

## How to fix it

Pass `stratified=False` for continuous targets, or pass an explicit time- or group-aware `folds=` splitter.
