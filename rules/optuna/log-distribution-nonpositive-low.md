Log-scale sampling requires a strictly positive lower bound (`low > 0` for `suggest_float`, `low >= 1` for `suggest_int`). Passing `0` or a negative literal raises `ValueError` during the first trial.

```diff lang="python"
-lr = trial.suggest_float("lr", 0.0, 1.0, log=True)
+lr = trial.suggest_float("lr", 1e-4, 1.0, log=True)
```

## What the rule reports

Calls to `suggest_float(..., log=True)` or `suggest_int(..., log=True)` whose `low` bound is `0`, `0.0`, or negative.

## How to fix it

Set `low` to a strictly positive lower bound (at least `1` for `suggest_int`), or set `log=False` when zero belongs in the search space.
