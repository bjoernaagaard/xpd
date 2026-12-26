Nested list data can fit both DataFrame orientations. Set orient explicitly so the values land in the intended columns.

```diff lang="python"
-pl.DataFrame([[1, 2], [3, 4]], schema=["x", "y"])
+pl.DataFrame([[1, 2], [3, 4]], schema=["x", "y"], orient="row")
```

## What the rule reports

Inferred first row (1, 3). Explicit row orientation gave (1, 2).

## How to fix it

Use `xpd check --fix --unsafe-fixes` to add `orient="row"` to the `DataFrame` call, or set `orient="col"` by hand if the nested lists represent columns.
