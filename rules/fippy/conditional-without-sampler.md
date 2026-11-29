`fippy` raises `ValueError("distribution='conditional' requires a sampler")` whenever `.cfi()`, `.rfi()`, `.sage(distribution="conditional")`, `.loo(distribution="conditional")`, or `.shapley(distribution="conditional")` is called on an `Explainer` created without `sampler=`. Passing `G=` with `distribution="marginal"` also raises `ValueError`.

```diff lang="python"
-explainer = fippy.Explainer(model.predict, X_train, loss=fippy.losses.absolute_error)
+explainer = fippy.Explainer(
+    model.predict, X_train, loss=fippy.losses.absolute_error, sampler=GaussianSampler(X_train)
+)
 res = explainer.cfi(X_val, y_val)
```

## What the rule reports

Calls to conditional importance methods on an `Explainer` constructed without `sampler=`, or `.loo(..., distribution="marginal", G=...)`.

## How to fix it

Pass a conditional sampler such as `fippy.samplers.GaussianSampler(X_train)` to `fippy.Explainer(..., sampler=...)`, and use `distribution="conditional"` whenever conditioning on `G=`.
