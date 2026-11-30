InterpretML blackbox explainers (`LimeTabular`, `ShapKernel`, `MorrisSensitivity`, `PartialDependence`) use their `data` argument to estimate feature distributions, sampling bounds, and baseline expectations. Passing holdout or test rows leaks test distribution statistics into the explainer.

```diff lang="python"
-explainer = LimeTabular(model, X_test)
+explainer = LimeTabular(model, X_train)
```

## What the rule reports

Calls to `LimeTabular`, `ShapKernel`, `MorrisSensitivity`, or `PartialDependence` passing a test- or holdout-named variable as the second positional argument or `data=`.

## How to fix it

Pass training or development background rows (`X_train`) when constructing the explainer, then call `explain_local(X_val, y_val)` on validation rows.
