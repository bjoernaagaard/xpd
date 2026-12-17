Branching on `isinstance(x, np.floating)` to call `.item()` repeats what `float` does. Call `float`.

```diff lang="python"
-value = res.fun.item() if isinstance(res.fun, np.floating) else res.fun
+value = float(res.fun)
```

## What the rule reports

The rule reports `x.item() if isinstance(x, np.floating) else x`, and the negated forms `(-x).item() if isinstance(x, np.floating) else -x` and `... else float(-x)`.

## How to fix it

`xpd check --fix --unsafe-fixes` applies the fix of this rule. Check the result, because an unsafe fix can change what the code does.

The unsafe fix writes `float(x)`. The result differs when `x` is a Python `int`, which the branch kept as an `int`, or a one-element array, which `float` accepts only with a deprecation warning.
