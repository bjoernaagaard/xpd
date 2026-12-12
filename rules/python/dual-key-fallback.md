Chaining `.get()` or `getattr()` across two different keys on the same object keeps a legacy field alias alive inside application logic, and `or` silently discards legitimate falsy values such as `0`, `False`, or `""`. Normalize external input once at the boundary and read one canonical name everywhere else.

```diff lang="python"
-def customer_id(payload: dict[str, str]) -> str | None:
-    return payload.get("customer_id") or payload.get("cust_id")
+def customer_id(payload: dict[str, str]) -> str | None:
+    return payload.get("customer_id")
```

## What the rule reports

The rule reports three forms of dual-key compatibility fallback on the same object:

- `obj.get("new_key") or obj.get("old_key")` (and chains starting with `obj.get("new_key", None)`).
- Nested `getattr(obj, "new_attr", getattr(obj, "old_attr", ...))` with two different attribute names on the same object.
- `getattr(obj, "new_attr", None) or getattr(obj, "old_attr", ...)` with two different attribute names on the same object.

Independent flags in an if condition can all affect the result. The rule skips those conditions. It also leaves alone fallbacks across two different objects, such as `overrides.get("host") or defaults.get("host")`, which layer configuration rather than aliasing a renamed key.

## How to fix it

Use `xpd plan` to review the expression and supply a replacement after confirming the canonical field. Preserve independent flags and intentional fallback values. An unsafe fix run leaves the choice to you.
