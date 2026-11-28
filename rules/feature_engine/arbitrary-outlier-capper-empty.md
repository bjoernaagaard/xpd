`ArbitraryOutlierCapper` raises `ValueError("Please provide at least 1 dictionary with the capping values.")` when both `max_capping_dict` and `min_capping_dict` are omitted, `None`, or empty.

```diff lang="python"
-capper = ArbitraryOutlierCapper()
+capper = ArbitraryOutlierCapper(max_capping_dict={"age": 100})
```

## What the rule reports

Calls to `ArbitraryOutlierCapper` that do not supply a non-empty `max_capping_dict` or `min_capping_dict`.

## How to fix it

Provide a column-to-bound mapping in `max_capping_dict`, `min_capping_dict`, or both.
