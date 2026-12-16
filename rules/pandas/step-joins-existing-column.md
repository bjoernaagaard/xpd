A pipeline step joins a column that an earlier step added already. `DataFrame.join` raises `ValueError: columns overlap but no suffix specified` when both frames have a column of one name. Add each column in one step, or replace it with `assign`.

```diff lang="python"
 def costs_again(orders: pd.DataFrame) -> pd.DataFrame:
-    new = pd.DataFrame(index=orders.index).assign(
-        total_cost=orders["unit_cost"] * orders["quantity"] + orders["shipping"],
-    )
-    return orders.join(new)
+    return orders.assign(
+        total_cost=orders["unit_cost"] * orders["quantity"] + orders["shipping"],
+    )
```

## What the rule reports

A pipeline is a function, or a statement at the top of a module, that passes one frame through other functions of the same module, as `frame.pipe(a).pipe(b)` or as `frame = a(frame)` followed by `frame = b(frame)` or `return b(frame)`. Each of those functions is a step. xpd reads the columns each step adds, with `.assign(name=...)`, `frame["name"] = ...` and `frame.join(pd.DataFrame(index=frame.index).assign(name=...))`.

The rule reports the line of a column that a step joins when an earlier step of the same pipeline adds that column. `xpd map` lists each pipeline with the columns its steps read and add.

xpd reads the source without running it. It leaves alone a column whose name the code computes, as in `frame[name]` or an f-string.

## How to fix it

Drop the step that adds the column a second time, or replace the column with `assign`, which overwrites a column that exists. Run `xpd check --plan` (or MCP `fix_plan`) for a refactor brief.
