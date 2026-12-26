`GlobalSklearnTransformer` calls `inverse_transform` on predictions at forecast time. When wrapping `FunctionTransformer(func)` without `inverse_func`, `inverse_transform` returns predictions unchanged in transformed units without raising an error.

```diff lang="python"
-tfm = GlobalSklearnTransformer(FunctionTransformer(np.log1p))
+tfm = GlobalSklearnTransformer(FunctionTransformer(np.log1p, inverse_func=np.expm1))
```

## What the rule reports

Calls to `mlforecast.target_transforms.GlobalSklearnTransformer` wrapping a `FunctionTransformer` with a forward `func` and no `inverse_func` (or `inverse_func=None`).

## How to fix it

Run `xpd check --fix --unsafe-fixes` to add `inverse_func` automatically for known bijections such as `np.log1p` (`np.expm1`). For other transforms, supply the matching `inverse_func` on `FunctionTransformer` (or via `xpd check --plan`), or use a reversible transformer such as `PowerTransformer`, `QuantileTransformer`, or `RobustScaler`.
