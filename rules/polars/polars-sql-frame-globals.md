Polars sql resolves table names from Python globals. Use SQLContext with explicit table bindings when the query should depend on named inputs.

```diff lang="python"
-pl.sql("SELECT * FROM df")
+pl.SQLContext(df=df).execute("SELECT * FROM df")
```

## What the rule reports

Implicit and explicit binding each returned 3 rows.

## How to fix it

Use `xpd check --fix --unsafe-fixes` to rewrite string-literal `pl.sql` calls to `pl.SQLContext(frames={...}).execute(...)`, or construct `SQLContext` by hand for dynamic queries.
