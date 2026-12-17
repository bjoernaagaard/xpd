The mean of `y_true == y_pred` is the accuracy. `accuracy_score` computes it and checks its inputs.

```diff lang="python"
-score = float(np.mean(np.asarray(y_true) == np.asarray(y_pred)))
+score = float(accuracy_score(y_true, y_pred))
```

## What the rule reports

The rule reports `np.mean(np.asarray(a) == np.asarray(b))`, and `np.mean(a == b)` when one side is a name such as `y`, `y_true`, `y_pred`, `labels` or `predictions`.

## How to fix it

`xpd check --fix --unsafe-fixes` applies the fix of this rule. Check the result, because an unsafe fix can change what the code does.

The unsafe fix writes `accuracy_score(a, b)` and imports it from `sklearn.metrics`. It raises when the lengths or the label types differ, where the mean broadcasts or compares unequal types. For two-dimensional label indicators it returns the share of rows that match in full, where the mean counts single entries, so pass `np.ravel` of both when the code meant entries.
