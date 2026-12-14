Module-level `__getattr__` shims hide renamed symbols and compatibility aliases behind dynamic attribute lookup, breaking plain-text search, IDE navigation, and static import analysis.

```diff lang="python"
-def __getattr__(name: str) -> object:
-    if name == "old_fn":
-        return new_fn
-    raise AttributeError(name)
+from .target import new_fn
```

## What the rule reports

The rule reports:

- Any top-level `def __getattr__(...)` in a non-`__init__.py` production module.
- Any top-level `def __getattr__(...)` in a package `__init__.py` that emits a deprecation warning (`warnings.warn`, `DeprecationWarning`, or `PendingDeprecationWarning`).

Plain PEP 562 lazy-import loaders in package `__init__.py` files (without deprecation warnings) are left alone.

## How to fix it

Run `uvx xpd@latest check --plan` and `uvx xpd@latest check --apply-plan` (or MCP `fix_plan` and `fix_apply_plan`) to migrate callers onto canonical imports and remove the dynamic `__getattr__` shim.
