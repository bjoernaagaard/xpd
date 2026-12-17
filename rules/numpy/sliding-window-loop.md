A loop that slices a trailing window at every position runs Python once per position. Build all windows as one view and reduce them in one call.

```diff lang="python"
-for t in range(lookback, x.size):
-    trailing[t] = np.mean(x[t - lookback : t])
+from numpy.lib.stride_tricks import sliding_window_view
+trailing[lookback:] = sliding_window_view(x[:-1], lookback).mean(axis=1)
```

## What the rule reports

The rule reports a `for t in range(...)` loop whose body slices `a[t - w : t]` or `a[t - w + 1 : t + 1]`, calls a reduction such as `mean`, `std` or `vdot`, and assigns `out[t]` or `out[t - 1]`.

## How to fix it

`xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) gives a refactor brief for this rule.

`sliding_window_view(a, w)` has one row per window and copies nothing. Reduce it with `.mean(axis=1)`, `.std(axis=1)` or `.sum(axis=1)`, or with `np.einsum("ij,ij->i", x, y)` for a dot product of two windowed arrays. Check the first output position: the view of `a` starts with the window that ends at index `w - 1`.
