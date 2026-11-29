`dspy.GEPA(..., track_best_outputs=True)` asserts that `track_stats` is `True`, and `track_stats` defaults to `False`.

```diff lang="python"
-optimizer = dspy.GEPA(metric=feedback_metric, auto="light", track_best_outputs=True)
+optimizer = dspy.GEPA(metric=feedback_metric, auto="light", track_stats=True, track_best_outputs=True)
```

## What the rule reports

Calls to `GEPA(...)` that set `track_best_outputs=True` without setting `track_stats=True`.

## How to fix it

Pass `track_stats=True` alongside `track_best_outputs=True`, or remove `track_best_outputs=True`.
