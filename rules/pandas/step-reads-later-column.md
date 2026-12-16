A pipeline step reads a column that a later step joins to the frame, so the column is not there yet when the step runs, and the read raises `KeyError`. Run the step that adds the column first.

```diff lang="python"
 def report(orders: pd.DataFrame) -> pd.DataFrame:
-    orders = margin(orders)
     orders = costs(orders)
+    orders = margin(orders)
     return orders
```

## What the rule reports

A pipeline is a function, or a statement at the top of a module, that passes one frame through other functions of the same module, as `frame.pipe(a).pipe(b)` or as `frame = a(frame)` followed by `frame = b(frame)` or `return b(frame)`. Each of those functions is a step. xpd reads the column names each step reads, with `frame["name"]`, `frame.loc[rows, "name"]` and `pd.col("name")`, and the names it adds, with `.assign(name=...)`, `frame["name"] = ...` and `frame.join(pd.DataFrame(index=frame.index).assign(name=...))`.

The rule reports a step that reads a column when a later step adds that column with `join`. `join` raises when the column exists already, so the frame cannot have the column before that later step, and the earlier read raises `KeyError`. A column that a later step adds with `assign` may also come from the input frame, so xpd leaves that read alone. `xpd map` lists each pipeline with the columns its steps read and add.

xpd reads the source without running it. It leaves alone a column whose name the code computes, as in `frame[name]` or an f-string.

## How to fix it

Move the step after the step that adds the column, or read the column in the step that adds it. Run `xpd check --plan` (or MCP `fix_plan`) for a refactor brief.
