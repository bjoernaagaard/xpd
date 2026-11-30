`user_splits_fixed` marks which entries of `user_splits` the solver must keep unchanged. Providing `user_splits_fixed` without `user_splits` raises `ValueError: user_splits must be provided.` when `fit()` runs.

```diff lang="python"
-optb = OptimalBinning(user_splits_fixed=[True, False])
+optb = OptimalBinning(user_splits=[10.0, 25.0], user_splits_fixed=[True, False])
```

## What the rule reports

Calls to `optbinning` binners passing a non-`None` `user_splits_fixed` without a non-`None` `user_splits` argument.

## How to fix it

Provide `user_splits` with the same length as `user_splits_fixed`, or omit `user_splits_fixed` to let the solver optimize all cutpoints.
