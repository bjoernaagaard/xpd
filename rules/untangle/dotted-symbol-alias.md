Re-binding a symbol from another workspace module via a module-level dotted assignment (`foo = other_mod.foo` or `old = other_mod.new`) leaves a stale compatibility alias after extracting code into a new module.

```diff lang="python"
-from pkg import telemetry_extract
-
-parse_tool_call_row = telemetry_extract.parse_tool_call_row
+from pkg.telemetry_extract import parse_tool_call_row
```

## What the rule reports

The rule reports top-level untyped assignments `name = mod.attr` in production non-`__init__.py` modules where `mod` resolves to a surveyed workspace module that defines or binds `attr`, excluding private `_name` bindings and `UPPER_CASE` constants.

Assignments reading attributes from external libraries (such as `config = alembic.context.config`) are excluded because `alembic` is not a surveyed workspace module.

## How to fix it

Run `uvx xpd@latest check --plan` and `uvx xpd@latest check --apply-plan` (or MCP `fix_plan` and `fix_apply_plan`) to update callers to import from the defining module directly and remove the alias.
