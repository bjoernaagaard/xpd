Dead functions and classes add maintenance burden and mislead readers searching the codebase.

## What the rule reports

Reports production definitions with no callers or external mentions (including `pyproject.toml`, YAML/TOML/JSON/INI/shell/Makefile/Dockerfile configs, and `module:attr` strings) across the surveyed workspace (Python, JavaScript/TypeScript, and Go).

## How to fix it

`xpd check --fix --unsafe-fixes` never deletes definitions. Run `xpd check --plan` and `xpd check --apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) with `confirm_delete: true` to delete a confirmed unused definition, or export it through a registered entry point if callers invoke it dynamically.
