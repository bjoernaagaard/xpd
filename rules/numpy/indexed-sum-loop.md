Summing `mat[i, idx[i]]` across `range(n)` runs a Python generator and indexes the array one scalar at a time. Gather every `(i, idx[i])` entry in one NumPy fancy-index call and reduce it in C.

```diff lang="python"
-welfare = sum(mat[i, masks[i]].item() for i in range(n_buyers))
+welfare = mat[np.arange(n_buyers), masks[:n_buyers]].sum().item()
```

## What the rule reports

The rule reports `sum(mat[i, idx[i]].item() for i in range(n))` when `mat` is a proven real floating-point NumPy array, `idx` is a proven pure sliceable sequence or array, and `n` is a proven pure integer, and `sum(mat[i, idx[i]] for i in range(n))` when `mat` is also proven two-dimensional.

## How to fix it

`xpd check --fix` applies the safe fix when `[tool.xpd] safe-numeric` is enabled (the default).

The fix replaces the Python generator sum with `mat[np.arange(n), idx[:n]].sum().item()` (or `.sum()` when the loop does not call `.item()`), using the file's local NumPy import alias.
