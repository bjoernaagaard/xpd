Optuna's stochastic samplers default to `seed=None`, so re-running the same study explores different trials and selects different hyperparameters (two 10-trial `TPESampler()` runs on Optuna 5.1.0 returned `0.0` vs `2.293475`, while `seed=0` reproduced `0.174626`).

```diff lang="python"
-sampler = optuna.samplers.TPESampler()
+sampler = optuna.samplers.TPESampler(seed=0)
```

## What the rule reports

Calls to `TPESampler`, `RandomSampler`, `CmaEsSampler`, `GPSampler`, `QMCSampler`, `NSGAIISampler`, and `NSGAIIISampler` without `seed=`.

## How to fix it

Pass an explicit integer `seed=` to the sampler constructor and pass that sampler into `optuna.create_study(sampler=...)`.
