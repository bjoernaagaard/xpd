`tslearn.metrics.soft_dtw_fast._njit_softmin3` divides by `-gamma` and uses `DBL_MAX` sentinel boundaries. With a negative `gamma`, `-gamma > 0` overflows `exp(DBL_MAX / (-gamma))` and silently returns `nan` from `soft_dtw`, `soft_dtw_normalized`, `soft_dtw_alignment`, `cdist_soft_dtw`, and `cdist_soft_dtw_normalized`.

```diff lang="python"
-score = soft_dtw_normalized(s1, s2, gamma=-1.0)
+score = soft_dtw_normalized(s1, s2, gamma=1.0)
```

## What the rule reports

Calls to `tslearn` Soft-DTW distance, alignment, loss, or barycenter APIs passing a negative `gamma` literal.

## How to fix it

Pass a strictly positive `gamma` (or `gamma=0.0` for the squared hard-DTW limit), and prefer `soft_dtw_normalized` / `cdist_soft_dtw_normalized` when you need a non-negative divergence with zero self-distance.
