An unimported production module is often dead code left behind after a refactor.

## What the rule reports

Reports non-entrypoint production modules with zero incoming imports in the workspace graph (Python, JS/TS, Go, Rust).

## How to fix it

Delete the unused module, or register it as an entry point in `pyproject.toml` if it is invoked externally.
