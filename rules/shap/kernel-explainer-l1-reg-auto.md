`l1_reg="auto"` in `KernelExplainer.shap_values()` emits a `DeprecationWarning` in SHAP 0.54. Choose an explicit regularization strategy such as `"num_features(10)"`, `"aic"`, or `"bic"`.

```diff lang="python"
-sv = kernel_explainer.shap_values(X_val, l1_reg="auto")
+sv = kernel_explainer.shap_values(X_val, l1_reg="num_features(10)")
```

## What the rule reports

Calls to `.shap_values(...)` passing `l1_reg="auto"`.

## How to fix it

Pass `"num_features(k)"`, `"aic"`, `"bic"`, or a float L1 penalty.
