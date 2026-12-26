A join to an aggregation of the same Polars frame can often be written as a window expression. Check the output names and how null keys should be grouped.

```diff lang="python"
-df.join(df.group_by("y").agg(total=expr.sum()), on="y")
+df.with_columns(total=expr.sum().over("y"))
```

## What the rule reports

Three rows with non-null keys gave equal frames.

## How to fix it

Use `xpd check --fix --unsafe-fixes` to rewrite matching `join` and `group_by().agg()` calls into `with_columns(...over(...))`, or edit the query by hand when join keys or options differ.
