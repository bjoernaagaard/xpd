`scipy.stats.ttest_1samp` warns `RuntimeWarning: Precision loss occurred in moment calculation` when every value of the sample is equal. The statistic is then infinite with a p-value of 0, or `nan` when the value equals `popmean`, and `confidence_interval()` collapses to the point. Under `-W error` or pytest's `filterwarnings = error` the warning raises. Handle a constant sample before the call.

```diff lang="python"
 def mean_interval(replicates, level):
+    if np.ptp(replicates) == 0:
+        return float(replicates[0]), float(replicates[0])
     low, high = stats.ttest_1samp(replicates, 0.0).confidence_interval(level)
     return float(low), float(high)
```

## What the rule reports

The rule reports a call to `ttest_1samp` in a function that has no guard: no call to `ptp`, and no `warnings.catch_warnings`, `simplefilter` or `filterwarnings`. `scipy.stats.mstats.ttest_1samp` is left alone, because it returns the same result without the warning. A sample of zeros does not warn, since its mean is zero, but any other constant sample does on SciPy 1.18.1.

## How to fix it

`xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) gives a refactor brief for this rule.

Return the degenerate result that the caller needs when `np.ptp(sample) == 0`. If the infinite or `nan` statistic is the wanted result, silence the warning inside `warnings.catch_warnings()` instead. `scipy.stats.t.interval` is no way around it, because it rejects `scale=0`.
