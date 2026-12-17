A loop that adds one element per pass to a running total does what `np.cumsum` does in one call.

```diff lang="python"
-total = 0.0
-for i in range(g.size):
-    total += g[i]
-    left[i] = total
+left = np.cumsum(g)
```

## What the rule reports

The rule reports a `for i in range(a.size)` loop (or one over `.shape`) whose body adds `a[i]` to a scalar with `acc += a[i]`, and one whose body sets `s[:, t] = s[:, t - 1] + g`. [`numpy/recurrence-loop`](recurrence-loop.md) reports the one-dimensional `s[t] = s[t - 1] + g`.

## How to fix it

`xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) gives a refactor brief for this rule.

Compute the running totals with `np.cumsum`, then replace the tests that read the total inside the loop with a mask or an `argmax` over the cumulative array. For a recurrence, build the increments as one array, prepend the start value and take `np.cumsum` along the step axis. Sums in a different order can differ in the last digits.
