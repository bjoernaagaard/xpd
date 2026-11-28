`optuna.create_study` raises `ValueError: Specify only one of direction and directions.` when both `direction=` and `directions=` are non-`None`.

```diff lang="python"
-study = optuna.create_study(direction="minimize", directions=["minimize", "maximize"])
+study = optuna.create_study(directions=["minimize", "maximize"])
```

## What the rule reports

Calls to `optuna.create_study` supplying both non-`None` `direction=` and `directions=` keyword arguments.

## How to fix it

Keep `direction=` for single-objective optimization, or `directions=` for multi-objective optimization.
