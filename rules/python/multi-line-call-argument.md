A call that runs over several lines inside another call's arguments is hard to read. Give its result a name on the line above, and pass the name.

```diff lang="python"
-frames.append(
-    pd.DataFrame(
-        {
-            "side": side,
-            "cost": cost,
-            "value": implied(kind, spread - d, markup),
-        }
-    )
-)
+value = implied(kind, spread - d, markup)
+frame = pd.DataFrame({"side": side, "cost": cost, "value": value})
+frames.append(frame)
```

## What the rule reports

The rule reports a call that runs over several lines and is an argument of another call.

## How to fix it

Inside a function, `xpd check --fix --unsafe-fixes` binds the inner call to a local named after its keyword or its callee, such as `format_result`. It offers no fix when moving the call could change what the outer callable or an earlier argument evaluates to. Run `xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) for parameterized forms.

Two argument lists are nested, so a reader has to match the brackets to see which argument
belongs to which call, and every line sits two or three levels deep. A name on the line above
says what the inner call builds, and the outer call then fits on one line.
