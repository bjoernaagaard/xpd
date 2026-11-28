`glum` removed the `newton-cg` solver because scikit-learn deprecated `sklearn.utils.optimize.newton_cg`, and raises `ValueError` during `fit`.

```diff lang="python"
-glm = GeneralizedLinearRegressor(family="poisson", solver="newton-cg")
+glm = GeneralizedLinearRegressor(family="poisson", solver="auto")
```

## What the rule reports

Calls to `GeneralizedLinearRegressor` or `GeneralizedLinearRegressorCV` with `solver="newton-cg"`.

## How to fix it

Use `solver="auto"`, `"irls-ls"`, `"irls-cd"`, `"lbfgs"`, `"closed-form"`, `"trust-constr"`, or `"irls-ls-monotonic"`.
