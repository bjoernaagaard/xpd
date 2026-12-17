Centering the columns, dividing by their standard deviation and replacing a near-zero deviation with 1 is what `StandardScaler` does.

```diff lang="python"
-mean = np.mean(x, axis=0)
-scale = np.std(x, axis=0)
-scale = np.where(scale > 1e-12, scale, 1.0)
-x_std = (x - mean) / scale
+scaler = StandardScaler().fit(x)
+x_std = scaler.transform(x)
```

## What the rule reports

The rule reports `(x - mean) / np.where(s > tol, s, 1)`, and `s = np.where(s > tol, s, 1)` in a function that calls `std`.

## How to fix it

`xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) gives a refactor brief for this rule.

`StandardScaler` uses the population deviation (`ddof=0`), as `np.std` does by default. It treats a deviation as zero below about 10 times the machine epsilon times the mean, so its threshold can differ from a hand-picked `tol`.
