Passing `approximate=` to `shap.TreeExplainer(...)` has been deprecated since SHAP 0.47. Pass `approximate=` when computing SHAP values instead.

```diff lang="python"
-explainer = shap.TreeExplainer(model, approximate=True)
-sv = explainer(X_val)
+explainer = shap.TreeExplainer(model)
+sv = explainer(X_val, approximate=True)
```

## What the rule reports

Calls to `TreeExplainer(...)` that pass `approximate=`.

## How to fix it

Remove `approximate=` from `TreeExplainer(...)` and pass it to `explainer(X, approximate=True)` or `explainer.shap_values(X, approximate=True)`.
