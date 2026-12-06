`reset_index(drop=True)` after a sort renumbers the rows in a second step. Pass `ignore_index=True` to the sort instead.

```diff lang="python"
-ordered = df.sort_values("load").reset_index(drop=True)
+ordered = df.sort_values("load", ignore_index=True)
```

## What the rule reports

The rule reports `df.sort_values("b").reset_index(drop=True)`, also after `sort_index`, `dropna`, `drop_duplicates`, `explode` and `sample`.

## How to fix it

`xpd check --fix` writes `df.sort_values("b", ignore_index=True)` on pandas 2.0 and later when the method is `sort_values`, `sort_index` or `dropna` and the file proves that `df` is a DataFrame: it comes from a pandas reader or constructor, `pd.concat`, a DataFrame method, a selection of rows or columns, a function of the same file that returns one, or a parameter annotated `pd.DataFrame`. These calls give the same frame on every input, the empty frame included.

`xpd check --fix --unsafe-fixes` applies the fix everywhere else. Check the result, because an unsafe fix can change what the code does. `reset_index` always gives a RangeIndex, and `drop_duplicates(ignore_index=True)`, and `sort_values(ignore_index=True)` of a Series on pandas 2, keep the old index of an empty input.
