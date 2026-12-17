A `linprog` call with `bounds=(p - 1, p)` on the data solves the dual of quantile regression. `QuantileRegressor` fits the same model.

```diff lang="python"
-result = linprog(-y, A_eq=np.vstack((np.ones(y.size), x.T)), b_eq=np.zeros(x.shape[1] + 1),
-                 bounds=(p - 1, p))
-coef = -result.eqlin.marginals
+model = QuantileRegressor(quantile=p, alpha=0.0, solver="highs").fit(x, y)
+coef = np.r_[model.intercept_, model.coef_]
```

## What the rule reports

The rule reports a `linprog` call with `bounds=(p - 1, p)`.

## How to fix it

`xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) gives a refactor brief for this rule.

`QuantileRegressor` minimizes the mean pinball loss plus `alpha` times the L1 norm of the slopes, so set `alpha` to the penalty of the hand-written problem, or 0 for none. Both use HiGHS, so the coefficients agree up to solver tolerance, but a problem with several optimal solutions can return another one.
