Distance, kernel, neural, and SGD estimators (`SVR`, `SVC`, `KNeighbors*`, `MLP*`, `SGD*`, `KernelRidge`) degrade sharply when input features sit on different scales (on features with scale ratio `1:1000`, unscaled `SVR` had RMSE `2.794` vs `1.153` scaled, and `KNeighborsRegressor` had `2.850` vs `0.827`).

```diff lang="python"
-pipe = make_pipeline(SimpleImputer(), SVR())
+pipe = make_pipeline(SimpleImputer(), StandardScaler(), SVR())
```

## What the rule reports

`Pipeline` and `make_pipeline` calls containing a strictly scale-sensitive estimator (`SVR`, `SVC`, `NuSVR`, `NuSVC`, `LinearSVR`, `LinearSVC`, `KNeighbors*`, `RadiusNeighbors*`, `MLP*`, `SGD*`, `KernelRidge`) with no scaler, normalizer, or `ColumnTransformer` step.

## How to fix it

Insert a scaler (`StandardScaler`, `RobustScaler`, `MinMaxScaler`, `PowerTransformer`, or `QuantileTransformer`) before the estimator inside the pipeline, or wrap heterogeneous columns in `ColumnTransformer`.
