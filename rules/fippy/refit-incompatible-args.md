In `fippy.Explainer.loo()` and `shapley()`, `restriction="refit"` requires `learner=` and raises `ValueError` if `distribution=` or `n_samples=` is passed.

```diff lang="python"
-res = explainer.loo(X_val, y_val, "refit", distribution="marginal", learner=est)
+res = explainer.loco(X_val, y_val, learner=est)
```

## What the rule reports

Calls to `.loo(..., "refit", ...)` or `.shapley(..., "refit", ...)` that omit `learner=` or pass non-`None` `distribution=` or `n_samples=`.

## How to fix it

Supply `learner=` and remove `distribution=` and `n_samples=`, or call the convenience method `explainer.loco(X_val, y_val, learner=est)`.
