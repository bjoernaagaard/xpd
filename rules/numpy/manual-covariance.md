Centering the columns and dividing their cross product by `n - ddof` is what `np.cov` does.

```diff lang="python"
-centered = x - x.mean(axis=0)
-cov = (centered.T @ centered) / (n - ddof)
+cov = np.atleast_2d(np.cov(x, rowvar=False, ddof=ddof))
```

## What the rule reports

The rule reports `(c.T @ c) / (n - ddof)` when the same function calls `mean` and assigns `c` from a subtraction, as in `c = x - x.mean(axis=0)`.

## How to fix it

`xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) gives a refactor brief for this rule.

Pass `rowvar=False` when observations are rows. `np.cov` returns a 0-d array for one column, so wrap it in `np.atleast_2d` when the code expects a matrix. Its result can differ from the hand-written one in the last digits.
