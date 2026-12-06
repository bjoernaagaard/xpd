`predict_interval` already returns the point predictions as its first value, so calling `predict` too runs the model twice. Unpack both from one `predict_interval` call.

```diff lang="python"
-y_pred = mapie.predict(X_test)
-_, y_pis = mapie.predict_interval(X_test)
+y_pred, y_pis = mapie.predict_interval(X_test)
```

## What the rule reports

The rule reports `predict` on the same object and the same rows as a `predict_interval` or
`predict_set` in the same block.

The rule matches the two calls by receiver and input. It can do so without resolving the receiver's class.

## How to fix it

The rewrite needs a new name and changes two statements. Run `xpd check --fix --unsafe-fixes` to apply the automatic fix, or `xpd check --plan` / MCP `fix_plan` when a site needs a refactor brief.

`predict_interval` and `predict_set` return the point predictions as their first value. With a
forest of 50 trees on one thread, both forms returned the same arrays, bit for bit, and the pair
of calls took longer than the single call:

| Calls | At 2,000 rows | At 20,000 rows |
| --- | --- | --- |
| `predict` and `predict_interval`, against `predict_interval` alone | 1.99 times | 1.99 times |
| `predict` and `predict_set`, against `predict_set` alone | 1.98 times | 1.97 times |

The two calls must be statements of the same block and name the same object and the same rows.
