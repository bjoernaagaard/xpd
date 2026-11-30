Disabling DSPy's response cache inside a `dspy.Module` defeats disk and memory caching across repeated evaluations and optimizer trials.

```diff lang="python"
 class AnswerModule(dspy.Module):
     def forward(self, question: str) -> dspy.Prediction:
-        with dspy.context(cache=False):
-            return self.predict(question=question)
+        return self.predict(question=question)
```

## What the rule reports

Calls to `dspy.configure_cache(...)` or `dspy.context(..., cache=False)` inside a `dspy.Module` subclass.

## How to fix it

Remove cache overrides from the module and pass `--no-cache` or `with dspy.context(cache=False):` in the evaluation runner when uncached repeats are needed.
