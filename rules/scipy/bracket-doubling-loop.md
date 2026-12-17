Doubling the upper end until the function changes sign brackets a root. `scipy.optimize.elementwise.bracket_root` does this, reports whether it found a bracket, and works element by element on arrays.

```diff lang="python"
-hi = 1.0
-while f(hi) < 0.0:
-    hi *= 2.0
-root = brentq(f, lo, hi)
+found = bracket_root(f, lo, 1.0, xmin=lo)
+root = find_root(f, found.bracket).x
```

## What the rule reports

The rule reports a `while` loop whose body doubles `hi` with `hi *= 2` and whose condition calls a function with `hi`. It also reports a `while` loop that sets `hi = np.where(mask, 2.0 * hi - lo, hi)`.

## How to fix it

`xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) gives a refactor brief for this rule.

Check `result.success`: the hand-written loop runs forever when the function never changes sign, where `bracket_root` stops after `maxiter` steps. Its bracket can differ from the doubled one, so a root solver may take other steps to the same root.
