Weighting the left and right slopes by the opposite grid spacings is the central difference that `np.gradient` computes on an uneven grid.

```diff lang="python"
-step = np.diff(v, axis=1) / np.diff(grid)
-central = (h_left * right + h_right * left) / (h_left + h_right)
+central = np.gradient(v, grid, axis=1)
```

## What the rule reports

The rule reports `(h_l * right + h_r * left) / (h_l + h_r)` in a function that calls `np.diff`.

## How to fix it

`xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) gives a refactor brief for this rule.

`np.gradient(v, grid, axis=k)` uses the same second-order formula at interior points and a one-sided difference at each end, where the hand-written form leaves `nan`. It raises for a grid with fewer than two points, so keep a guard for that case.
