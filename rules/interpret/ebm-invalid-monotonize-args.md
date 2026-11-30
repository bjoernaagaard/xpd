`EBM.monotonize(term, increasing="auto", passthrough=0.0)` accepts only `"auto"`, `True`, `False`, or `None` for `increasing`, and requires `passthrough` in `[0.0, 1.0]`. Passing `"ascending"`, `"increasing"`, `-1`, or `passthrough > 1.0` raises `ValueError`.

```diff lang="python"
-ebm.monotonize(0, increasing="ascending", passthrough=1.5)
+ebm.monotonize(0, increasing=True, passthrough=0.0)
```

## What the rule reports

Calls to `.monotonize(...)` passing an invalid literal for `increasing` or a `passthrough` literal outside `[0.0, 1.0]`.

## How to fix it

Set `increasing=True`, `increasing=False`, or `increasing="auto"`, and keep `passthrough` between `0.0` and `1.0`.
