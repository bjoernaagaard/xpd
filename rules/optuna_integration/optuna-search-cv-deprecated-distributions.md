`OptunaSearchCV.fit()` explicitly rejects deprecated Optuna distributions (`UniformDistribution`, `LogUniformDistribution`, `DiscreteUniformDistribution`, `IntUniformDistribution`, and `IntLogUniformDistribution`) with `ValueError`.

```diff lang="python"
-search = OptunaSearchCV(est, {"alpha": optuna.distributions.LogUniformDistribution(1e-3, 10.0)})
+search = OptunaSearchCV(est, {"alpha": optuna.distributions.FloatDistribution(1e-3, 10.0, log=True)})
```

## What the rule reports

Deprecated Optuna distribution constructors passed inside an `OptunaSearchCV(...)` call.

## How to fix it

Use `optuna.distributions.FloatDistribution` (with `log=True` or `step=` as needed) and `optuna.distributions.IntDistribution`.
