`skrub.choose_float` and `skrub.choose_int` raise `ValueError("To use log space 'low' must be > 0")` whenever `log=True` is combined with a zero or negative lower bound.

```diff lang="python"
-lr = skrub.choose_float(0.0, 1.0, log=True, name="lr")
+lr = skrub.choose_float(1e-4, 1.0, log=True, name="lr")
```

## What the rule reports

Calls to `choose_float` or `choose_int` with `log=True` and a literal zero or negative `low` bound (positional or keyword).

## How to fix it

Set `low` to a strictly positive value when searching in log space, or remove `log=True` for linear sampling.
