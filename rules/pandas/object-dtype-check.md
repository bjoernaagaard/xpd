pandas 3 stores text in the `str` dtype, so a check for `object` is False for a text column. Use `pd.api.types.is_string_dtype`.

```diff lang="python"
-is_text = df["name"].dtype == object
+is_text = pd.api.types.is_string_dtype(df["name"])
```

## What the rule reports

The rule reports `df["k"].dtype == object`, `select_dtypes(include="object")`, `is_object_dtype(df["k"])`, `df["k"].dtype in ("object", "category")` and `df["k"].dtype.name == "object"`, which are False for a text column, because pandas 3 stores text in the `str` dtype. It leaves `dtype.kind == "O"` alone, which is still True for a text column.

## How to fix it

`xpd check --fix --unsafe-fixes` writes `["object", "str"]` in `select_dtypes`, which keeps selecting both object and text columns on pandas 3.

Checks on `dtype == object`, `is_object_dtype`, `dtype.name == "object"`, `dtypes == object`, `dtype in (...)`, and custom `select_dtypes` spellings emit a fix plan instead of auto-rewriting, because `is_string_dtype` returns false for an object column holding mixed or non-text values. Replace them with `pd.api.types.is_string_dtype(...)` when the check targets text columns. The rule leaves a `select_dtypes` call alone when its list already names both `object` and `"str"`.
