PyMC distributions removed the legacy `sd=` parameter in favor of `sigma=`, so passing `sd=` raises `TypeError`.

```diff lang="python"
-beta = pm.Normal("beta", mu=0.0, sd=1.0)
+beta = pm.Normal("beta", mu=0.0, sigma=1.0)
-noise = pm.HalfNormal("noise", sd=1.0)
+noise = pm.HalfNormal("noise", sigma=1.0)
```

## What the rule reports

Keyword argument `sd=` on PyMC scale-parameterized distributions such as `Normal`, `HalfNormal`, `LogNormal`, `StudentT`, `TruncatedNormal`, `ZeroSumNormal`, `GaussianRandomWalk`, `AR`, and `SkewNormal`.

## How to fix it

Rename `sd=` to `sigma=`.
