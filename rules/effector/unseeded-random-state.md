Effector defaults to `random_state=21` for reproducible subsampling and region partitioning. Explicitly passing `random_state=None` turns off seeding and makes results non-deterministic across runs.

```diff lang="python"
-ale = effector.ALE(X_val, model.predict, random_state=None)
+ale = effector.ALE(X_val, model.predict, random_state=0)
```

## What the rule reports

Calls to `ALE`, `RHALE`, `PDP`, `DerPDP`, `ShapDP`, `FeatureEffect`, or `explain` passing `random_state=None`.

## How to fix it

Pass a fixed integer `random_state` (such as `0` or `21`), or omit `random_state` to keep effector's reproducible default.
