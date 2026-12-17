`-expm1(-2 k dt) / (2 k)`, the variance of an Ornstein-Uhlenbeck step, divides by zero at `k = 0`. `dt * exprel(-2 k dt)` is the same value and stays finite.

```diff lang="python"
-var = sigma**2 * -math.expm1(-2.0 * kappa * dt) / (2.0 * kappa)
+var = sigma**2 * dt * exprel(-2.0 * kappa * dt)
```

## What the rule reports

The rule reports `expm1(-2 * k * dt)` from `math` or NumPy when the same assignment or `return` also divides by `(2 * k)`.

## How to fix it

`xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) gives a refactor brief for this rule.

`scipy.special.exprel(x)` is `(exp(x) - 1) / x`, evaluated accurately near 0 and equal to 1 at 0, so `dt * exprel(-2 k dt)` equals `-expm1(-2 k dt) / (2 k)` and gives `dt` at `k = 0`. It returns a NumPy float, so call `.item()` where the code needs a Python float.
