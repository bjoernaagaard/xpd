An unimported production module is often dead code left behind after a refactor.

## What the rule reports

Reports non-entrypoint production modules with zero incoming imports or external references (including `pyproject.toml`, YAML/TOML/JSON/INI/shell/Makefile/Dockerfile configs, and `module:attr` strings) in the workspace graph (Python, JS/TS, Go, Rust).

## How to fix it

`xpd check --fix --unsafe-fixes` never deletes modules. Run `xpd check --plan` and `xpd check --apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) with `confirm_delete: true` to delete a confirmed unused module, or register it as an entry point in `pyproject.toml` if it is invoked externally.
