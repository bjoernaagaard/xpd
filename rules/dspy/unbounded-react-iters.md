`dspy.ReAct(...)` defaults to `max_iters=20`, allowing runaway tool loops to burn latency and tokens when an explicit iteration cap is not set.

```diff lang="python"
-agent = dspy.ReAct("question -> answer", tools=[search_tool])
+agent = dspy.ReAct("question -> answer", tools=[search_tool], max_iters=6)
```

## What the rule reports

Calls to `dspy.ReAct(...)` or `ReAct(...)` that omit `max_iters=...` (excluding calls forwarding `**kwargs`).

## How to fix it

Pass an explicit `max_iters=...` limit matched to the task's tool budget.
