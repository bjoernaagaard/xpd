A non-`__init__.py` module whose body contains only re-export imports (plus optional `__all__`, symbol aliases, or deprecation warnings) pointing at other workspace modules is a compatibility barrel that duplicates import paths.

```diff lang="python"
-from pkg.service import fetch_items
+from pkg.dal import fetch_items
```

## What the rule reports

The rule reports production non-`__init__.py` Python modules (excluding `.pyi` stubs, `conftest.py`, `__main__.py`, dynamic modules, and configured entry points) whose statements consist exclusively of docstrings, imports, `__all__`, aliases, or `warnings.warn(...)` calls, and whose non-`__future__`/non-`warnings` imports resolve to surveyed workspace modules.

Package `__init__.py` public facades and modules re-exporting external third-party or standard-library symbols are excluded.

## How to fix it

Run `uvx xpd@latest check --plan` and `uvx xpd@latest check --apply-plan` (or MCP `fix_plan` and `fix_apply_plan`) to migrate callers onto the defining modules directly, then delete the orphaned compatibility module with explicit `confirm_delete: true`.
