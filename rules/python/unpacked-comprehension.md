A dict literal that unpacks a comprehension with `**` is hard to read. Build the dict first and add the computed keys in a loop, or give the comprehension a name.

```diff lang="python"
 def row(model, limits):
-    return {"id": model.id, **{f"limit_{k}": v for k, v in limits.items()}}
+    out = {"id": model.id}
+    for name, value in limits.items():
+        out[f"limit_{name}"] = value
+    return out
```

## What the rule reports

The rule reports a dict literal that unpacks a dict comprehension with `**`.

## How to fix it

Inside a function, `xpd check --fix --unsafe-fixes` builds the dict into the variable it is assigned to, with a loop for the comprehension. A dict that is returned, or assigned to a name used before, gets no fix rather than a placeholder name. Run `xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) for parameterized forms.

The literal builds a dict, unpacks it and merges it in one expression. A reader has to work
through the comprehension to know which keys the result has.
