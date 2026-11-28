`LightGBMTuner` raises `ValueError("`valid_sets` is required.")` at initialization when `valid_sets` is omitted or `None`.

```diff lang="python"
-tuner = LightGBMTuner(params, dtrain)
+tuner = LightGBMTuner(params, dtrain, valid_sets=[dtrain, dval])
```

## What the rule reports

Calls to `LightGBMTuner` that omit `valid_sets` or pass `valid_sets=None`.

## How to fix it

Pass validation datasets via `valid_sets=`, or switch to `LightGBMTunerCV` for cross-validated tuning without a separate validation dataset.
