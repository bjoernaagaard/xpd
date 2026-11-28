`MinHashEncoder` computes min-hash and max-hash pairs when `minmax_hash=True`, so an odd `n_components` raises `ValueError` during `fit`.

```diff lang="python"
-enc = MinHashEncoder(n_components=31, minmax_hash=True)
+enc = MinHashEncoder(n_components=32, minmax_hash=True)
```

## What the rule reports

Calls to `MinHashEncoder` that pass `minmax_hash=True` with an odd integer literal for `n_components`.

## How to fix it

Pass an even integer for `n_components` when `minmax_hash=True`, or drop `minmax_hash=True`.
