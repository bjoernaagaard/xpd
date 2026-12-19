`scipy.stats.ttest_1samp`, `ttest_rel` and `ttest_ind` warn `RuntimeWarning: Precision loss occurred in moment calculation` when the values they test are constant and not all zero. Under `-W error` or pytest's `filterwarnings = error` the warning raises. Handle the constant case before the call.

| Function | Warns when | Result |
| --- | --- | --- |
| `ttest_1samp(a, popmean)` | every value of `a` is equal | infinite statistic with p = 0, or `nan` when the value equals `popmean` |
| `ttest_rel(a, b)` | every difference `a - b` is equal | infinite statistic with p = 0, or `nan` when `a` equals `b` |
| `ttest_ind(a, b)` | either sample is constant | infinite statistic with p = 0, or `nan` when both hold the same value, only when both are constant; one constant sample still warns |

With a constant sample, `confidence_interval()` collapses to the point.

```diff lang="python"
 def mean_interval(replicates, level):
+    if np.ptp(replicates) == 0:
+        return float(replicates[0]), float(replicates[0])
     low, high = stats.ttest_1samp(replicates, 0.0).confidence_interval(level)
     return float(low), float(high)
```

## What the rule reports

The rule reports a call to `ttest_1samp`, `ttest_rel` or `ttest_ind` in a production function that has no guard: no call to `ptp`, and no `warnings.catch_warnings`, `simplefilter` or `filterwarnings`. Test files (`tests/**`, `test_*.py`, `*_test.py`, `conftest.py`) are skipped, because test suites supply controlled inputs and typically run under pytest's `filterwarnings = ["error"]`. The `scipy.stats.mstats` versions are left alone, because they return the same results without the warning. Constant input of zeros does not warn, because its mean is zero, but any other constant input does on SciPy 1.18.1. `ttest_rel` with `a` equal to `b` returns `nan` without a warning.

## How to fix it

`xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) gives a refactor brief for this rule.

Test the values the function checks for spread: `np.ptp(sample) == 0` for `ttest_1samp`, `np.ptp(a - b) == 0` for `ttest_rel`, and `np.ptp(a) == 0 or np.ptp(b) == 0` for `ttest_ind`. Return the degenerate result that the caller needs. If the infinite or `nan` statistic is the wanted result, silence the warning inside `warnings.catch_warnings()` instead. `scipy.stats.t.interval` is no way around it, because it rejects `scale=0`.
