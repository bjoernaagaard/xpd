`skore.evaluate(..., splitter=...)` accepts a float test fraction, an integer fold count, a scikit-learn cross-validation splitter, or the literal string `"prefit"`. Any other string (such as `"kfold"`) raises `ValueError`.

```diff lang="python"
-report = skore.evaluate(est, X, y, splitter="kfold")
+report = skore.evaluate(est, X, y, splitter=5)
```

## What the rule reports

Calls to `evaluate` passing a string literal other than `"prefit"` for `splitter=`.

## How to fix it

Pass `splitter="prefit"` for an already-fitted estimator, an integer fold count, a float holdout fraction, or a scikit-learn splitter instance.
