A loop that draws a bootstrap sample of the rows and refits on it once per pass fits the resampled models one after another. `BaggingRegressor` and `BaggingClassifier` fit the same resampled clones in parallel.

```diff lang="python"
-models = []
-for b in range(200):
-    idx = rng.choice(len(y), len(y))
-    models.append(clone(est).fit(X[idx], y[idx]))
+bag = BaggingRegressor(est, n_estimators=200, bootstrap=True, n_jobs=-1, random_state=0).fit(X, y)
+models = bag.estimators_
```

## What the rule reports

The rule reports a loop over `range(...)` that assigns a row sample from `choice`, `integers`, `randint`, `resample` or `df.sample(replace=True)` and passes it to `fit`. A bootstrap of a whole pipeline or of a metric is often written this way on purpose, so the severity is warning and not error.

## How to fix it

Run `xpd check --plan` and `xpd check --apply-plan` (or MCP `fix_plan` and `fix_apply_plan`) to apply a parameterized fix plan with your chosen values.

- `BaggingRegressor` or `BaggingClassifier(est, n_estimators=..., bootstrap=True, n_jobs=-1)` keeps the clones in `estimators_` and the rows each drew in `estimators_samples_`.
- For a confidence interval of a statistic, `scipy.stats.bootstrap(data, statistic, vectorized=True)`.
