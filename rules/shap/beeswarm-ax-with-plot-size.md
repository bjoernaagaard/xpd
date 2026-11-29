`shap.plots.beeswarm(..., ax=ax)` raises `ValueError` unless `plot_size=None` is also passed, because `plot_size` defaults to `"auto"` and SHAP refuses to resize an externally supplied axes.

```diff lang="python"
-shap.plots.beeswarm(explanation, ax=ax, show=False)
+shap.plots.beeswarm(explanation, ax=ax, plot_size=None, show=False)
```

## What the rule reports

Calls to `beeswarm(...)` that pass a non-`None` `ax=` without `plot_size=None`.

## How to fix it

Pass `plot_size=None` whenever supplying `ax=`, and configure the figure dimensions via `plt.subplots(figsize=...)`.
