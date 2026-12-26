`feature_perturbation=` on `shap.LinearExplainer` is deprecated and emits a `FutureWarning` in favor of passing an explicit masker (`shap.maskers.Independent`, `shap.maskers.Impute`, or `shap.maskers.Partition`).

```diff lang="python"
-explainer = shap.LinearExplainer(model, X_train, feature_perturbation="interventional")
+explainer = shap.LinearExplainer(model, shap.maskers.Independent(X_train))
```

## What the rule reports

Calls to `LinearExplainer(...)` passing a non-`None` `feature_perturbation=`.

## How to fix it

Wrap the background data in `shap.maskers.Independent(X_train)` for interventional SHAP or `shap.maskers.Impute(X_train)` for correlation-dependent SHAP. `xpd check --fix --unsafe-fixes` wraps raw positional or `masker=` background data in `shap.maskers.Independent(...)` (for `"interventional"`) or `shap.maskers.Impute(...)` (for `"correlation_dependent"`) and removes `feature_perturbation=`, or removes `feature_perturbation=` when an explicit `shap.maskers.*` masker is already passed. Other forms (such as dynamic `feature_perturbation=` values or splatted arguments) emit a `replace-node` fix plan via `xpd check --plan`.
