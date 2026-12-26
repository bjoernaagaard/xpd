A number from a float64 array is a float already, and so is arithmetic on it. Drop the `float()`, and keep it only for text, an int, or a float32.

```diff lang="python"
 def cheapest(n: int):
     prices = np.linspace(0.0, 1.0, n)
     best = int(prices.argmin())
-    return float(prices[best]), float(prices[best] * 2)
+    return prices[best], prices[best] * 2
```

## What the rule reports

The rule reports `float()` around a subscript, a name, an attribute or non-division arithmetic
(division `/` is handled by `python/same-type-conversion`), in a file that imports `numpy` or
`pandas` and does not also import `torch`, `jax`, `tensorflow`, `xarray`, `cupy`, `dask`, `mlx`,
`polars`, or `sympy`, when the file proves the value is a float64 scalar: an element of an array
annotated `NDArray[np.float64]` or built by `np.zeros`, `np.ones`, `np.linspace` or with
`dtype=float`, and arithmetic on such numbers and ints. It leaves alone a value whose dtype the
caller chooses, such as an element of a parameter annotated `np.ndarray` or `pd.Series` or of a
container from a dict, which may be float32, an int or text. It also leaves alone a string, a
value whose name points at text (such as a regex group, a split, a header or the environment),
a `return` inside a function annotated with `float`, and an assignment annotated with `float`.

## How to fix it

`xpd check --fix --unsafe-fixes` unwraps `float(value)` to `value` (or `(value)` for arithmetic expressions). It is unsafe because the file does not prove whether the value is text, an integer that needs conversion, or a `float32`.

A number taken from a float64 array or a Series is an `np.float64`, and so is arithmetic on it.
On NumPy 2.5.5 and pandas 3.1.1, `isinstance(value, float)` was True for `a[0]`, `a[0] * 3`,
`s.iloc[0]`, `s.sum()` and `s.max()`. Keep the call in four cases: the value is text, the value is an int that has to become
a float, the array holds float32, or `ty` requires narrowing from `np.floating[Any]` (such as `np.vdot(a, b)`). For NumPy scalars that `ty` types as `np.floating[Any]`, prefer `.item()` (which `ty` types as `float` and `xpd` allows everywhere) or `float()` in a `-> float` return or `: float` assignment.
