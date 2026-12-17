Splitting the rows into `k + 1` blocks and pairing each block with all rows before it is rolling-origin cross-validation. `TimeSeriesSplit` yields these splits.

```diff lang="python"
-blocks = np.array_split(rows, k + 1)
-folds = [(rows[: blocks[i][0]], blocks[i]) for i in range(1, k + 1)]
+folds = list(TimeSeriesSplit(n_splits=k).split(rows))
```

## What the rule reports

The rule reports `np.array_split(rows, k + 1)` in a function that slices a training prefix as `rows[: blocks[i][0]]`.

## How to fix it

`xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) gives a refactor brief for this rule.

`TimeSeriesSplit` gives every test block `n // (k + 1)` rows and adds the remainder to the first training set, while `array_split` makes the first blocks one row longer. So the block edges can move by a row, and tests that pin fold sizes change. Pass `gap` to leave rows out between training and test, and `test_size` to fix the block size.
