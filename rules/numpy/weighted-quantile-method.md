NumPy 2 accepts `weights=` in `np.quantile`, `np.percentile`, `np.nanquantile` and `np.nanpercentile` only with `method="inverted_cdf"`. Any other method, including the default `"linear"`, raises `ValueError: Only method 'inverted_cdf' supports weights`.

```diff lang="python"
-cut = np.quantile(losses, 0.95, weights=probabilities)
+cut = np.quantile(losses, 0.95, weights=probabilities, method="inverted_cdf")
```

## What the rule reports

The rule reports `weights=` in a call to one of the four functions when the call passes `method=` as a string other than `"inverted_cdf"`, or passes no method at all. A method held in a variable is left alone, because the rule cannot see its value.

On NumPy 2.5.5, `"linear"`, `"lower"`, `"nearest"`, `"median_unbiased"` and `"averaged_inverted_cdf"` all raise with weights. NumPy 1.x has no `weights=` keyword, so the call raises `TypeError` there.

## How to fix it

`xpd check --fix --unsafe-fixes` applies the fix of this rule. Check the result, because an unsafe fix can change what the code does.

The unsafe fix writes `method="inverted_cdf"`. That method returns an observed value, the smallest one whose cumulative weight reaches the quantile, and it does not interpolate between values. If the code needs an interpolated estimate such as `"averaged_inverted_cdf"`, compute it by hand from the sorted values and cumulative weights instead.
