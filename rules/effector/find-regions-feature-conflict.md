`find_regions()` checks `if (feature is None) == (features is None)` and raises `ValueError`. Pass a single `feature` (returning a `Partition`) or `features=` (returning `{feature_name: Partition}`), never both or neither.

```diff lang="python"
-regions = ale.find_regions("wind", features="heterogeneous")
+regions = ale.find_regions(feature="wind")
```

## What the rule reports

Calls to `.find_regions(...)` that provide both `feature` and `features`, or omit both.

## How to fix it

Pass `feature="col"` (or positional `"col"`) for one feature, or `features="heterogeneous"` / `features=["col_a", "col_b"]` for multiple features. `xpd check --fix --unsafe-fixes` clears `feature` when both arguments are supplied, and `xpd check --plan` offers an `inject-call-arg` plan to set `feature` when neither is supplied (including explicit `feature=None`).
