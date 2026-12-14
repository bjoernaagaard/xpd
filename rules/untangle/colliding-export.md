Defining the same public top-level symbol name in multiple production modules forces readers and coding agents to rely on import paths to disambiguate search hits.

```diff lang="python"
-class Plan:
-    pass
+class ExpansionPlan:
+    pass
```

## What the rule reports

Reports public top-level `def`, `async def`, and `class` definitions whose exact name is defined in two or more distinct production modules in the same workspace.

The rule leaves alone:

- Private names starting with `_`, `@overload` stubs, and conventional entry names (`main`, `cli`, `app`, `setup`, `register`, `upgrade`, `downgrade`, `lifespan`, `Input`, `Output`).
- Decorated web/CLI/RPC route handlers (`@router.*`, `@app.*`, `@mcp.*`, `@*.command`).
- `__init__.py`, `__main__.py`, migration scripts (`alembic/versions/`, `migrations/`), tests, and scripts.

## How to fix it

Qualify each colliding name with its domain word (such as `ExpansionPlan` and `StorageCyclePlan`) so one plain-text search lands on one definition. Run `uvx xpd@latest check --plan` and `uvx xpd@latest check --apply-plan` (or MCP `fix_plan` and `fix_apply_plan`) to rename the symbol across the workspace.
