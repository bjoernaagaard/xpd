Importing a `_private` helper from a public sibling module inside the same package hides shared dependencies behind an internal name and bypasses cross-package private-import checks such as Ruff `PLC2701`.

```diff lang="python"
-from pkg.capital import _check_limits
+from pkg._capital_limits import _check_limits
```

## What the rule reports

Reports `from` imports in production non-`__init__.py` modules that import a single-underscore `_private` symbol from a non-`_private` sibling module in the same top-level package.

The rule leaves alone:

- Imports from dedicated private helper modules whose own filename starts with `_` (such as `pkg._capital_limits`).
- Package `__init__.py` facades and test files.
- Dunder attributes such as `__version__`.

## How to fix it

Either promote the shared helper to a public name and update callers, or extract shared internal helpers into a dedicated concept-named `_private` module. Run `uvx xpd@latest check --plan` and `uvx xpd@latest check --apply-plan` (or MCP `fix_plan` and `fix_apply_plan`) to update the import statement.
