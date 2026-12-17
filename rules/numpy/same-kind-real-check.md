`astype(float, casting="same_kind")` raises `TypeError` for complex, string and object arrays, so code uses it as a check that the input is real. A boolean array passes, because NumPy casts `bool` to `float` safely, and the check returns ones and zeros. Test the dtype kind instead.

```diff lang="python"
-try:
-    result = np.asarray(values).astype(float, casting="same_kind")
-except TypeError as exc:
-    raise ValueError("values must be real") from exc
+array = np.asarray(values)
+if array.dtype.kind not in "iuf":
+    raise ValueError("values must be real")
+result = array.astype(float)
```

## What the rule reports

The rule reports `astype` with `casting="same_kind"` and a float target: `float`, a NumPy float type such as `np.float64`, or a float dtype string such as `"float64"`. Casts to other targets and other casting modes are left alone.

On NumPy 2.5.5, `np.array([True, False]).astype(float, casting="same_kind")` returns `array([1., 0.])`, while `<U1`, `complex128` and `object` arrays raise `TypeError`.

## How to fix it

`xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) gives a refactor brief for this rule.

The dtype kinds `i`, `u` and `f` are signed integers, unsigned integers and floats. The new check rejects booleans, so callers that passed boolean masks now get the error.
