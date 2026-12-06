Computing local variables only to pass them straight into `.assign(a=a, b=b, c=c)` duplicates every column name across both the assignment lines and the keyword list. Inline each expression directly in `.assign(...)`.

```diff lang="python"
 def add_metrics(frame: pd.DataFrame) -> pd.DataFrame:
-    net = frame["imports"] - frame["exports"]
-    total = frame["imports"] + frame["exports"]
-    ratio = frame["imports"] / frame["exports"]
-    return frame.assign(net=net, total=total, ratio=ratio)
+    return frame.assign(
+        net=frame["imports"] - frame["exports"],
+        total=frame["imports"] + frame["exports"],
+        ratio=frame["imports"] / frame["exports"],
+    )
```

## What the rule reports

The rule reports a `.assign(...)` call that passes three or more `name=name` keyword arguments whose keyword name and local variable identifier are identical.

The rule leaves alone `.assign(...)` calls with fewer than three echoed keywords, calls that pass inline expressions, and calls that unpack a computed mapping.

## How to fix it

Run `xpd check --fix --unsafe-fixes` to apply the automatic fix, or `xpd check --plan` / MCP `fix_plan` when a site needs a refactor brief.

Inline each expression directly inside `.assign(...)` and delete the temporary local variable.
