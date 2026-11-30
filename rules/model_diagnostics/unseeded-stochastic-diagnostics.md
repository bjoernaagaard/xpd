`compute_permutation_importance`, `plot_permutation_importance`, `compute_partial_dependence`, `compute_marginal`, and `plot_marginal` subsample rows (via `n_max`) or permute feature columns randomly using `rng=None` by default, causing diagnostic tables and plots to drift between runs.

```diff lang="python"
-compute_permutation_importance(model.predict, X_val, y_val)
+compute_permutation_importance(model.predict, X_val, y_val, rng=0)
-compute_marginal(y_val, y_pred, X_val, feature_name="x0", n_max=500, rng=None)
+compute_marginal(y_val, y_pred, X_val, feature_name="x0", n_max=500, rng=0)
```

## What the rule reports

Calls to `compute_permutation_importance`, `plot_permutation_importance`, `compute_partial_dependence`, `compute_marginal`, or `plot_marginal` outside tests where `rng=` is omitted or explicitly `None`.

## How to fix it

Pass a fixed integer seed (`rng=0`) or a seeded `numpy.random.default_rng(0)` instance.
