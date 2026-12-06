Filtering the `_merge` column after `merge(indicator=True)` builds an anti join by hand. On pandas 3, use `how="left_anti"` or `how="right_anti"` instead.

```diff lang="python"
-merged = left.merge(right, on="key", how="left", indicator=True)
-unmatched = merged[merged["_merge"] == "left_only"]
+unmatched = left.merge(right, on="key", how="left_anti")
```

## What the rule reports

The rule reports `m[m["_merge"] == "left_only"]` after `merge(..., indicator=True)`.

## How to fix it

Run `xpd check --fix --unsafe-fixes` to apply the automatic fix, or `xpd check --plan` / MCP `fix_plan` when a site needs a refactor brief.

The anti join returns the rows, columns and row labels of the filtered merge without the `_merge` column, so the columns of the right frame hold missing values.
