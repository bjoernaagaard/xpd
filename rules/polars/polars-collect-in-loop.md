Collect inside a loop can execute a separate query on each iteration. Build the queries first and use collect_all when they are independent.

```diff lang="python"
-lf.collect()
+pl.collect_all([lf] * 3)
```

## What the rule reports

Three collect calls produced the same three frames as collect_all in the probe.

## How to fix it

Use `xpd check --fix --unsafe-fixes` to rewrite simple `for` loops and list comprehensions into `pl.collect_all`, or edit more complex loops by hand.
