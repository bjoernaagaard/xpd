A comprehension that runs over more than one line is hard to read. Write a loop, or give the expression for one item a name and a function.

```diff lang="python"
 def stacks(trades):
-    return {
-        str(lot): Stack(group["spread"].to_numpy(), group["mw"].cumsum().to_numpy())
-        for lot, group in trades.groupby("lot", sort=False)
-    }
+    found = {}
+    for lot, group in trades.groupby("lot", sort=False):
+        spread = group["spread"].to_numpy()
+        depth = group["mw"].cumsum().to_numpy()
+        found[str(lot)] = Stack(spread, depth)
+    return found
```

## What the rule reports

The rule reports a comprehension or generator expression that runs over more than one line.

## How to fix it

Inside a function, xpd can turn a list or dict comprehension into a loop in a return, an assignment, or a call argument. It can build into a fresh assignment target directly. When an exception could expose a partial result, it builds the collection separately before assigning it. xpd names the new local after what it holds: the assignment target, the keyword or dict key the comprehension is passed under, the plural of its item (`names` for `row["name"]`), or `count_by_name` for a dict of `row["count"]` by `row["name"]`. When none of these gives a free name, or a loop variable is used elsewhere in the function, xpd offers no fix. A comprehension at module level stays, because a loop there would run at import and leave its variables as globals.

Apply the fix with `xpd check --fix --unsafe-fixes`. The additional locals and the lifetime of their values are observable.

A comprehension that needs several lines holds more than one step, and its result stands before
the loop that makes it, so a reader goes through it twice. The loop gives each step its own line
and its own name, in the order it runs.
