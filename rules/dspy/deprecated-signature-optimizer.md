`dspy.SignatureOptimizer` is deprecated in DSPy and prints a removal warning on construction.

```diff lang="python"
-optimizer = dspy.SignatureOptimizer(metric=exact_match)
+optimizer = dspy.COPRO(metric=exact_match)
```

## What the rule reports

Calls to `SignatureOptimizer(...)` through a module attribute or direct import in files that import `dspy`.

## How to fix it

Replace `SignatureOptimizer` with `dspy.COPRO` (or `dspy.MIPROv2` / `dspy.GEPA` for newer prompt optimization workflows).
