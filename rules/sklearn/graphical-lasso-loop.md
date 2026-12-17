A loop that, for each index `i`, takes the covariance block of the other indices, solves a lasso on it and writes the row and column back is block coordinate-descent graphical lasso. `sklearn.covariance.graphical_lasso` computes the same sparse precision matrix.

```diff lang="python"
-for _ in range(sweeps):
-    for i in indices:
-        other = indices != i
-        gram = covariance[other][:, other]
-        beta = lasso_row(gram, sample[other, i], coefficients[i, other], penalty)
-        coefficients[i, other] = beta
-        covariance[i, other] = covariance[other, i] = gram @ beta
+covariance, precision = graphical_lasso(sample, alpha=penalty)
```

## What the rule reports

The rule reports `C[other][:, other]` or `C[np.ix_(other, other)]` inside a `for` loop that also assigns `C[i, other]`. A loop that only reads the block, such as a Schur complement per row, is left alone. It reports at hint severity, because a bespoke solver can be a deliberate choice.

## How to fix it

`xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) gives a refactor brief for this rule.

`graphical_lasso` stops when its dual gap falls below `tol` and each inner lasso below `enet_tol`. It does not check the KKT conditions. In a probe of 200 random problems from dynd/scikit-com#72 with scikit-learn 1.10.0, the result failed a KKT certificate at 1e-12 in 170 problems at the default `tol=enet_tol=1e-4`, and in 156 at 1e-8. At 1e-12, 30 failed it or raised `FloatingPointError` ("Non SPD result"). If callers need a KKT-certified precision matrix, keep the bespoke loop and record it as a gap.
