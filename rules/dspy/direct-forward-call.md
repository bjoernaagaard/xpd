Calling `.forward(...)` directly on a `dspy.Module` or predictor skips `Module.__call__`, which breaks callbacks, MLflow tracing, `dspy.track_usage`, and optimizer trace capture.

```diff lang="python"
-result = self.respond.forward(question=question)
+result = self.respond(question=question)
```

## What the rule reports

In files that import `dspy`, the rule looks for keyword-based calls and receivers initialized with DSPy constructors. It skips receivers assigned from other constructors in the class, including helpers such as BridgeRuntime whose only entry point is `forward`. It also excludes `super().forward(...)` and `self.forward(...)` inside `def __call__` (where delegating from `__call__` to `self.forward` avoids infinite recursion).

## How to fix it

Invoke the sub-module or predictor directly with `module(...)` so DSPy runs `__call__`.
