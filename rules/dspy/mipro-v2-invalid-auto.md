`dspy.MIPROv2(auto=...)` validates `auto` against `{None, "light", "medium", "heavy"}` and raises `ValueError` for any other string.

```diff lang="python"
-optimizer = dspy.MIPROv2(metric=score, auto="fast")
+optimizer = dspy.MIPROv2(metric=score, auto="light")
```

## What the rule reports

Calls to `MIPROv2(...)` that pass a string literal other than `"light"`, `"medium"`, or `"heavy"` to `auto=`.

## How to fix it

Pass `"light"`, `"medium"`, `"heavy"`, or `None` (with explicit `num_candidates` and `num_trials` in `compile()`).
