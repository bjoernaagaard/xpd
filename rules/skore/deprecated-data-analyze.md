`report.data.analyze()` is a deprecated alias for `report.data.summarize()` and emits a `FutureWarning` in skore 0.29.

```diff lang="python"
-summary = report.data.analyze()
+summary = report.data.summarize()
```

## What the rule reports

Calls to `.data.analyze(...)` in files that import `skore`.

## How to fix it

Call `.data.summarize(...)` instead. Safe autofixes apply directly with `xpd check --fix`.
