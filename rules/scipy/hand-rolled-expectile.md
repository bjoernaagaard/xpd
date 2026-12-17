Weighting sorted prefix and suffix sums by `1 - tau` and `tau` and finding where the mean crosses the data computes an expectile. `scipy.stats.expectile` computes it.

```diff lang="python"
-values = np.sort(sample)
-lower = np.cumsum(values)
-upper = np.cumulative_sum(values[::-1], include_initial=True)[-2::-1]
-k = np.arange(1, values.size + 1)
-means = ((1 - tau) * lower + tau * upper) / ((1 - tau) * k + tau * (values.size - k))
-return float(means[max(1, np.count_nonzero(means > values)) - 1])
+return float(expectile(sample, alpha=tau))
```

## What the rule reports

The rule reports `((1 - tau) * lower + tau * upper) / ((1 - tau) * k + tau * (n - k))` in a function that calls `cumsum` or `cumulative_sum`.

## How to fix it

`xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) gives a refactor brief for this rule.

`scipy.stats.expectile` needs SciPy 1.12 or later. It solves for the root with a bracketing solver, so its result can differ from the closed-form split in the last digits.
