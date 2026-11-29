Effector query methods (`eval`, `eval_heter`, `heter_score`, `importance`, `importances`, `plot`, `payload`) accept either a boolean `mask=` or a `rule=` string/`Rule`, never both. Passing both raises `ValueError`.

```diff lang="python"
-y = ale.eval("wind", xs, mask=tight_mask, rule="interconnector < 200")
+y = ale.eval("wind", xs, rule="interconnector < 200")
```

## What the rule reports

Calls to effector query methods that supply non-`None` values for both `mask=` and `rule=`.

## How to fix it

Pass either `mask=` or `rule=`, not both.
