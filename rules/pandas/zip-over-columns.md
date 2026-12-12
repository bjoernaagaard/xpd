A loop over zipped columns runs Python once for every row. Compute on whole columns instead.

```diff lang="python"
-out = [load * weight for load, weight in zip(df["load"], df["weight"])]
+out = (df["load"] * df["weight"]).tolist()
```

## What the rule reports

The rule reports a loop or comprehension over `zip(df["a"], df["w"])`, which works on one pair of values at a time. It reports only when every argument of `zip` is a text-labeled column on a frame-like name, or a `.values`, `.to_numpy()` or `.tolist()`. It leaves `dict(zip(...))` alone, because it isn't a loop. The rule doesn't run on test files.

## How to fix it

Run `xpd check --fix --unsafe-fixes` for directly fixable forms, and `xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) for parameterized forms.

Keep the result as a Series when the next step takes one, and call `tolist` only where the next step needs a list.
