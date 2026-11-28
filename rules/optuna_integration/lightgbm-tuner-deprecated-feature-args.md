`LightGBMTuner` and `LightGBMTunerCV` emit a deprecation `UserWarning` when `feature_name=` or `categorical_feature=` is passed, because LightGBM 4.6 removed those parameters from `lgb.train` and `lgb.cv`.

```diff lang="python"
-tuner = LightGBMTuner(params, dtrain, valid_sets=[dval], categorical_feature=["cat_col"])
+dtrain = lgb.Dataset(X_train, label=y_train, categorical_feature=["cat_col"])
+tuner = LightGBMTuner(params, dtrain, valid_sets=[dval])
```

## What the rule reports

Calls to `LightGBMTuner` or `LightGBMTunerCV` with non-`None` `feature_name=` or `categorical_feature=`.

## How to fix it

Declare `feature_name` and `categorical_feature` on the `lightgbm.Dataset` constructor instead of passing them to the tuner.
