The `prefix`, `format`, and `parser` arguments on `dspy.InputField` and `dspy.OutputField` are deprecated in DSPy and have no effect at runtime.

```diff lang="python"
-answer: str = dspy.OutputField(prefix="Answer:", desc="Short factual answer")
+answer: str = dspy.OutputField(desc="Short factual answer")
```

## What the rule reports

Calls to `InputField(...)` or `OutputField(...)` that pass `prefix=`, `format=`, or `parser=`.

## How to fix it

Remove the deprecated keyword arguments. Use `desc=` for field instructions and Python type annotations or Pydantic types for output structure.
