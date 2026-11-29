`effector.FeatureEffect.plot()` compares multiple methods (such as PDP, ALE, and RHALE) that have different uncentered baselines. Passing `centering=False` emits a warning and silently coerces to `centering="zero_integral"`.

```diff lang="python"
-fe.plot("wind", centering=False)
+fe.plot("wind", centering="zero_integral")
```

## What the rule reports

Calls to `FeatureEffect.plot(..., centering=False)`.

## How to fix it

Pass `centering="zero_integral"` (or `centering=True`) or `centering="zero_start"`.
