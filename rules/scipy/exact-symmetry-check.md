Comparing a matrix with its transpose builds the transpose and a full boolean array. `scipy.linalg.issymmetric` checks the same thing in place.

```diff lang="python"
-if not np.array_equal(matrix, matrix.T):
+if not issymmetric(matrix):
     raise ValueError("matrix must be symmetric")
```

## What the rule reports

The rule reports `np.array_equal(m, m.T)`.

## How to fix it

`xpd check --fix --unsafe-fixes` applies the fix of this rule. Check the result, because an unsafe fix can change what the code does.

The unsafe fix writes `issymmetric(m)` and imports it from `scipy.linalg`. With its default tolerances of zero it tests exact equality, as `array_equal` does. It raises for an array that isn't two-dimensional, where `array_equal` returns `False`, and it treats `nan` entries as unequal, as `array_equal` does.
