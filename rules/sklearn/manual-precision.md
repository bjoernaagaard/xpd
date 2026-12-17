Counting the rows where prediction and truth both equal a class, and dividing by the rows predicted as that class, is the class precision. `precision_score` computes it for every class at once.

```diff lang="python"
-n1 = np.count_nonzero(y_pred == 1)
-q1 = np.count_nonzero((y_true == 1) & (y_pred == 1)) / n1
+q0, q1 = precision_score(y_true, y_pred, labels=[0, 1], average=None, zero_division=np.nan)
```

## What the rule reports

The rule reports `np.count_nonzero((t == k) & (p == k)) / d` and the same with `np.sum`.

## How to fix it

`xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) gives a refactor brief for this rule.

When the denominator counts the true labels of the class, the ratio is the recall, so use `recall_score`. Pass `zero_division=np.nan` where the code returned `nan` for a class it never predicted.
