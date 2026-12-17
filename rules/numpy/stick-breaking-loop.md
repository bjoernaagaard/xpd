A loop that breaks a piece off a remainder of 1 at each pass computes a cumulative product. Compute every remainder in one call.

```diff lang="python"
-remaining = 1.0
-for i, frac in enumerate(fractions):
-    gaps[i] = remaining * frac
-    remaining -= gaps[i]
+remaining = np.cumprod(np.concatenate(([1.0], 1.0 - fractions[:-1])))
+gaps = remaining * fractions
```

## What the rule reports

The rule reports a loop over `enumerate`, `range` or `zip` that follows `rem = 1.0`, subtracts a piece with `rem -= piece`, and multiplies by `rem` or divides by it.

## How to fix it

`xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) gives a refactor brief for this rule.

The remainder before piece `i` is the product of `1 - f` over the earlier fractions, so `np.cumprod` gives all of them. To go the other way, from pieces to fractions, take the remainders as `1 - np.cumsum` of the earlier pieces and divide with `np.divide(pieces, remaining, where=remaining > tol)`. Products and sums in a different order can differ in the last digits.
