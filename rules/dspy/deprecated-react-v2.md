`dspy.ReActV2` is a deprecated compatibility alias for `dspy.ReAct` in DSPy 3.5 and is scheduled for removal in DSPy 3.6.

```diff lang="python"
-agent = dspy.ReActV2("question -> answer", tools=[search])
+agent = dspy.ReAct("question -> answer", tools=[search])
```

## What the rule reports

Calls to `ReActV2(...)` through a module attribute or direct import in files that import `dspy`.

## How to fix it

Call `dspy.ReAct(...)` instead. Module-qualified calls apply automatically with `xpd check --fix`.
