`Winsorizer` and `OutlierTrimmer` with `capping_method="quantiles"` interpret `fold` as a tail quantile in `(0, 0.20]` (default `"auto"` = `0.05`) and raise `ValueError` for values outside that range, such as IQR multipliers (`1.5`, `3`) or upper percentiles (`0.95`).

```diff lang="python"
-capper = Winsorizer(capping_method="quantiles", fold=1.5)
+capper = Winsorizer(capping_method="quantiles", fold=0.05)
```

## What the rule reports

Calls to `Winsorizer` or `OutlierTrimmer` with `capping_method="quantiles"` and a numeric `fold` literal outside `(0, 0.20]`.

## How to fix it

Pass a tail fraction in `(0, 0.20]` (such as `0.05`) or `fold="auto"`.
