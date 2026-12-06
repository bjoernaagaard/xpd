A NumPy array as a default argument is one array that every call shares, so a write to it shows up in later calls. Default to None and build the array inside the function.

```diff lang="python"
-def add_one(acc=np.zeros(2)):
+def add_one(acc=None):
+    acc = np.zeros(2) if acc is None else acc
     acc += 1
     return acc
```

## What the rule reports

The rule reports `def f(acc=np.zeros(2))` when the function writes into `acc`, because every call shares the one default array.

Writes include augmented assignment, an indexed assignment and methods such as `fill` or `sort`.

## How to fix it

Run `xpd check --fix --unsafe-fixes` to apply the automatic fix, or `xpd check --plan` / MCP `fix_plan` when a site needs a refactor brief.
