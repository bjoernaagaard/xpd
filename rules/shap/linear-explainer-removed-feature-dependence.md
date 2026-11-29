`feature_dependence=` was removed from `shap.LinearExplainer` and raises `ValueError`. Choose correlation handling through `shap.maskers.Independent` or `shap.maskers.Impute`.

```diff lang="python"
-explainer = shap.LinearExplainer(model, X_train, feature_dependence="correlation_dependent")
+explainer = shap.LinearExplainer(model, shap.maskers.Impute(X_train))
```

## What the rule reports

Calls to `LinearExplainer(...)` passing `feature_dependence=`.

## How to fix it

Remove `feature_dependence=` and wrap the background data in `shap.maskers.Independent(X_train)` or `shap.maskers.Impute(X_train)`.
