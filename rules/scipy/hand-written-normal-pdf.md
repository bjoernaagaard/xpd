`exp(-u²/2) / sqrt(2π)` is the standard normal density. Use one normal implementation instead of writing it again.

```diff lang="python"
-density = np.exp(-0.5 * z * z) / np.sqrt(2.0 * np.pi)
+density = norm.pdf(z)
```

## What the rule reports

The rule reports `exp(-0.5 * u * u) / sqrt(2.0 * pi)` and `exp(-0.5 * u ** 2) / sqrt(2 * pi)`, written with NumPy or with `math`.

## How to fix it

`xpd check --fix --unsafe-fixes` applies the fix of the NumPy form, and `xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) gives a refactor brief for the `math` form. Check the result, because an unsafe fix can change what the code does.

The unsafe fix writes `norm.pdf(u)` and imports `norm` from `scipy.stats`, which can differ in the last digit. For one Python float at a time, `norm.pdf` is much slower than `math.exp`, so the `math` form gets a brief: call the project's normal distribution object if it has one, and keep a scalar fast path only where a profile shows it matters.
