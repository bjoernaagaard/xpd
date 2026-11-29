Predictive feature importance (LOCO, SAGE, PFI, CFI, RFI) measures how much held-out loss degrades when a feature or feature group is removed or perturbed. Evaluating on `X_train` measures in-sample fit rather than generalization.

```diff lang="python"
-res = explainer.loco(X_train, y_train, learner=est)
+res = explainer.loco(X_val, y_val, learner=est)
```

## What the rule reports

Calls to `.loco()`, `.pfi()`, `.cfi()`, `.rfi()`, `.sage()`, `.loo()`, or `.shapley()` passing a training-named feature matrix as `X`.

## How to fix it

Pass held-out validation or future-period observations `(X_val, y_val)` to the importance call while keeping `(X_train, y_train)` in `Explainer` and `set_y_train`.
