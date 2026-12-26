`model_diagnostics` validates `functional` against `("mean", "median", "expectile", "quantile")` and requires `0 < level < 1` for quantile and expectile functionals and score objects (`PinballLoss`, `HomogeneousQuantileScore`, `HomogeneousExpectileScore`, `ElementaryScore`). Invalid values such as `functional="mode"` or `level=0`, `level=1`, or `level=90` raise `ValueError`.

```diff lang="python"
-decompose(y_val, y_pred, scoring_function=PinballLoss(level=90), functional="quantile", level=90)
+decompose(y_val, y_pred, scoring_function=PinballLoss(level=0.9), functional="quantile", level=0.9)
```

## What the rule reports

Calls to `model_diagnostics` scoring or calibration APIs with a string literal `functional` outside `("mean", "median", "expectile", "quantile")`, or a numeric literal `level` outside the open interval `(0, 1)`.

For `level`, the rule flags integer literals (`0`, `1`, `90`), negated numeric literals (`-0.5`, `-1`), zero-valued float literals (`0.`, `.0`, `0e2`), float literals with a nonzero integer part and a non-negative exponent (`1.0`, `1_0.0`, `1e2`), positive-exponent decimals with a nonzero tenths digit (`0.5e1`, `.1e1`), and unary `+` equivalents (`+1`, `+1.0`).

The rule matches literals by syntax without float parsing, so valid values and dynamic expressions stay untouched. Valid literals such as `0.5`, `.5`, `0.0_5`, `5e-1`, `0.05e1`, and `+0.5` pass, along with non-literal unary expressions whose runtime sign is unknown (such as `-dynamic_level` or `--0.5`). Out-of-range scientific literals whose value depends on shifting across multiple decimal places (such as `0.05e2` or `10e-1`) and IEEE-754 boundary rounding (`1e-324`, `0.99999999999999999`) fall outside syntax matching and stay unreported.

## How to fix it

Choose one of `"mean"`, `"median"`, `"expectile"`, or `"quantile"` for `functional`, and express `level` as a fraction strictly between `0` and `1` (such as `0.5` or `0.9`).
