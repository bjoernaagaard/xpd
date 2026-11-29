Using holdout or test rows as the background dataset for `shap.TreeExplainer`, `shap.Explainer`, `shap.KernelExplainer`, `shap.LinearExplainer`, or `shap.PermutationExplainer` sets the SHAP baseline (`expected_value`) and interventional reference distribution from held-out data.

```diff lang="python"
-explainer = shap.TreeExplainer(model, X_test)
+explainer = shap.TreeExplainer(model, shap.sample(X_train, 100))
```

## What the rule reports

SHAP explainer constructors whose `data`/`masker` (second positional or keyword) argument is a test or holdout variable.

## How to fix it

Pass a background sample drawn from the training or development partition (for example `shap.sample(X_train, 100)`), then explain validation or test observations with `explainer(X_val)`.
