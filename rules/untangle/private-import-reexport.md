Importing a symbol from a private submodule or private name couples callers to internal layout when the package already re-exports that exact same object through its public API.

```diff lang="python"
-from pkg._internal import compute_total
+from pkg import compute_total
```

## What the rule reports

Reports top-level cross-module `from` imports targeting a private module segment (such as `pkg._internal`) or private symbol name when workspace facts prove an existing public module explicitly re-exports the exact same object in static `__all__`, preserves initialization order (no new import cycle or unguarded import side effects), and avoids local binding collisions.

The rule leaves alone:

- Private helpers that have no existing public re-export (it never automatically publishes private helpers).
- Private attribute or state accesses such as `cart._items`, which remain owned by Ruff `SLF001` and human review.
- Intentional internal imports inside private implementation modules, package facades themselves, cycle-creating imports, dynamic imports, and external third-party packages.

## How to fix it

Run `uvx xpd@latest check --plan` and `uvx xpd@latest check --apply-plan` (or MCP `fix_plan` and `fix_apply_plan`) to rewrite the import statement to the proven public re-export path.
