`inplace=True` gives no speedup and keeps the call out of a method chain. Assign the result instead.

```diff lang="python"
-df.dropna(inplace=True)
+df = df.dropna()
```

## What the rule reports

The rule reports any other `inplace=True`, which gives no speedup and keeps the call out of a method chain.

## How to fix it

`xpd check --fix` writes `df = df.dropna()` on pandas 3 when `df` is a DataFrame that its own function made, with a pandas reader, constructor, `pd.concat`, a method or a selection, and that no other name can reach before the call. Copy-on-write then keeps every other object apart from `df`. The fix stays unsafe when `df` is a parameter or a global, when an earlier line assigns it to another name, passes it to a function other than `len` or `print`, puts it in a container, a closure or a comprehension, or keeps a lazy object that refers to it, such as a `groupby`, a window, `df.items()`, `df.loc` or `df.style`. The safe fix covers `rename`, `drop`, `dropna`, `fillna`, `ffill`, `bfill`, `sort_values`, `sort_index`, `reset_index`, `set_index`, `drop_duplicates`, `replace`, `interpolate`, `clip`, `where`, `mask`, `rename_axis` and `query`, which leave the same frame either way.

`xpd check --fix --unsafe-fixes` applies the fix everywhere else. Check the result, because an unsafe fix can change what the code does. The unsafe fix writes `df = df.dropna()` too.

The fix applies only to a call that stands alone as a statement, on a name, an attribute or a subscript. It drops comments between the arguments of the call.

Other names bound to the receiver no longer see the change after the fix.
