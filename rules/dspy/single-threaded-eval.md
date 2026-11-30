`dspy.Evaluate(...)` defaults to `num_threads=None`, executing evaluation examples sequentially on a single thread and magnifying wall-clock latency.

```diff lang="python"
-evaluator = dspy.Evaluate(devset=devset, metric=metric)
+evaluator = dspy.Evaluate(devset=devset, metric=metric, num_threads=8)
```

## What the rule reports

Calls to `dspy.Evaluate(...)` or `Evaluate(...)` that omit `num_threads` (excluding calls forwarding `**kwargs`).

## How to fix it

Pass an explicit `num_threads=...` budget suited to your model proxy or provider rate limits.
