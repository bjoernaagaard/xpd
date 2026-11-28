`MinHashEncoder` raises `ValueError("minmax_hash encoding is not supported with the murmur hashing function")` during `fit` when `hashing="murmur"` is combined with `minmax_hash=True`.

```diff lang="python"
-enc = MinHashEncoder(n_components=30, hashing="murmur", minmax_hash=True)
+enc = MinHashEncoder(n_components=30, hashing="fast", minmax_hash=True)
```

## What the rule reports

Calls to `MinHashEncoder` that set both `hashing="murmur"` and `minmax_hash=True`.

## How to fix it

Switch `hashing` to `"fast"` (the default) when enabling `minmax_hash=True`, or disable `minmax_hash`.
