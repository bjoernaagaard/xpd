Running score decomposition, Murphy diagrams, reliability diagrams, bias diagnostics, marginal plots, or permutation importance on training rows (`y_train` / `X_train`) measures in-sample overfit rather than held-out calibration and generalization.

```diff lang="python"
-decompose(y_train, model.predict(X_train), scoring_function=SquaredError())
+decompose(y_val, model.predict(X_val), scoring_function=SquaredError())
-compute_permutation_importance(model.predict, X_train, y_train, rng=0)
+compute_permutation_importance(model.predict, X_val, y_val, rng=0)
```

## What the rule reports

Calls to `decompose`, `plot_murphy_diagram`, `compute_bias`, `plot_bias`, `plot_reliability_diagram`, `compute_marginal`, `plot_marginal`, `compute_permutation_importance`, or `plot_permutation_importance` whose target or feature argument names a training split.

## How to fix it

Evaluate `model_diagnostics` on held-out validation or out-of-fold predictions (`y_val`, `X_val`, `y_oof`, `X_oof`).
