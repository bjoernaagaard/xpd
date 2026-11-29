`fippy.Explainer.shapley()` checks `if n_jobs != 1` and raises `ValueError("n_jobs > 1 is not supported for shapley()")`.

```diff lang="python"
-res = explainer.shapley(X_val, y_val, "marginalize", distribution="marginal", n_samples=50, n_jobs=-1)
+res = explainer.shapley(X_val, y_val, "marginalize", distribution="marginal", n_samples=50)
```

## What the rule reports

Calls to `.shapley(...)` passing `n_jobs=` with any value other than `1`.

## How to fix it

Remove `n_jobs=` or set `n_jobs=1`.
