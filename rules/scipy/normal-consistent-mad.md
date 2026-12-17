Multiplying the median absolute deviation by `1.4826`, or dividing it by `norm.ppf(0.75)`, makes it a consistent estimate of the normal standard deviation. `median_abs_deviation` does this itself with `scale="normal"`.

```diff lang="python"
-scale = 1.4826 * median_abs_deviation(x)
+scale = median_abs_deviation(x, scale="normal")
```

## What the rule reports

The rule reports `1.4826 * median_abs_deviation(x)`, `median_abs_deviation(x) * 1.4826` and `median_abs_deviation(x) / norm.ppf(0.75)`. It also reports `K * mad` when a module constant `K` is assigned from `norm.ppf(0.75)`, as in `K = 1 / norm.ppf(0.75)`, and the function assigns `mad` from `median_abs_deviation`.

## How to fix it

`xpd check --fix --unsafe-fixes` applies the fix of this rule, and `xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) gives a refactor brief for the module-constant form. Check the result, because an unsafe fix can change what the code does.

The unsafe fix writes `median_abs_deviation(x, scale="normal")`. The exact constant is `1.482602218505602`, so results that used `1.4826` change in the seventh digit.
