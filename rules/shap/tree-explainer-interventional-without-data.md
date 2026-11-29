`shap.TreeExplainer(model, feature_perturbation="interventional")` without a background dataset emits a `FutureWarning` and silently falls back to `"tree_path_dependent"`.

```diff lang="python"
-explainer = shap.TreeExplainer(model, feature_perturbation="interventional")
+explainer = shap.TreeExplainer(model, shap.sample(X_train, 100), feature_perturbation="interventional")
```

## What the rule reports

Calls to `TreeExplainer` requesting `feature_perturbation="interventional"` with `data=None` or no `data` argument.

## How to fix it

Pass a background sample from the training data (typically 100 to 1000 rows), or switch to `feature_perturbation="tree_path_dependent"`.
