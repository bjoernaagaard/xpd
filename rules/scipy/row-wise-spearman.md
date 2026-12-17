Ranking each row, centering the ranks and dividing their dot product by the norms computes Spearman's correlation row by row. `scipy.stats.pearsonr` on the ranks with `axis=1` computes it.

```diff lang="python"
-x = rankdata(left, axis=1)
-y = rankdata(right, axis=1)
-x -= x.mean(axis=1, keepdims=True)
-y -= y.mean(axis=1, keepdims=True)
-rho = np.einsum("ij,ij->i", x, y) / (np.linalg.norm(x, axis=1) * np.linalg.norm(y, axis=1))
+rho = pearsonr(rankdata(left, axis=1), rankdata(right, axis=1), axis=1).statistic
```

## What the rule reports

The rule reports `x -= x.mean(axis=1, keepdims=True)` when the same function assigns `x` from `rankdata`.

## How to fix it

`xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) gives a refactor brief for this rule.

`pearsonr` returns `nan` for a constant row and warns with `ConstantInputWarning`, so silence that warning where the code already treated constant rows as `nan`. `spearmanr` has no row-wise `axis` for two matrices, which is why the ranks go through `pearsonr`.
