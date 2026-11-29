`effector.ShapDP(..., backend=...)` raises `ValueError` for any backend other than `"shap"` or `"shapiq"`.

```diff lang="python"
-shap_dp = effector.ShapDP(X_val, model.predict, backend="tree")
+shap_dp = effector.ShapDP(X_val, model.predict, backend="shap")
```

## What the rule reports

Calls to `ShapDP(...)` passing a string literal for `backend=` other than `"shap"` or `"shapiq"`.

## How to fix it

Pass `backend="shap"` (the default) or `backend="shapiq"`.
