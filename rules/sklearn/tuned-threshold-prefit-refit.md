`TunedThresholdClassifierCV(..., cv="prefit")` raises `ValueError: When cv='prefit', refit cannot be True.` because `refit` defaults to `True`.

```diff lang="python"
-tuned = TunedThresholdClassifierCV(clf, cv="prefit", scoring="f1")
+tuned = TunedThresholdClassifierCV(clf, cv="prefit", refit=False, scoring="f1")
```

## What the rule reports

Calls to `sklearn.model_selection.TunedThresholdClassifierCV` with `cv="prefit"` that omit `refit=False`.

## How to fix it

Pass `refit=False` and fit on a held-out calibration split (never on training rows), or pass a real cross-validation splitter to `cv=` so threshold tuning runs out of fold.
