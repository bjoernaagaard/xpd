`glum` rejects combining `monotonic_constraints` with explicit `A_ineq`/`b_ineq` matrices or with L1 regularization (`l1_ratio > 0`), raising `ValueError` during `fit`.

```diff lang="python"
-glm = GeneralizedLinearRegressor(formula="x1 + x2", monotonic_constraints={"x1": "increasing"}, l1_ratio=0.5)
+glm = GeneralizedLinearRegressor(formula="x1 + x2", monotonic_constraints={"x1": "increasing"}, l1_ratio=0)
```

## What the rule reports

Calls to `GeneralizedLinearRegressor` or `GeneralizedLinearRegressorCV` that pass `monotonic_constraints` together with `A_ineq`/`b_ineq` or a positive literal `l1_ratio`.

## How to fix it

Use pure L2 regularization (`l1_ratio=0`) with `monotonic_constraints`, and do not mix `monotonic_constraints` with manual `A_ineq`/`b_ineq` matrices.
