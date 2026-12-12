A thin wrapper function called from only one place adds indirection without reuse.

## What the rule reports

Reports undecorated top-level production Python functions whose body is a single call delegating at least one parameter (and not a pure pass-through already handled by `python/pass-through-function`) when the function has exactly one call site across the surveyed workspace and is not referenced dynamically or as a callback.

## How to fix it

When the sole call is in the same module, the wrapped target is stable and unshadowed, parameters are bound once in the same evaluation order, and added arguments are plain literals (with no defaults, decorators, async/generator semantics, rebinding, exports, or reflection), run `uvx xpd@latest check --fix --unsafe-fixes` to redirect the sole call site while preserving the wrapper definition. Removing the resulting unreferenced wrapper definition remains an explicit opt-in plan (`untangle/unreferenced` with `confirm_delete: true`).

For wrappers where call redirection cannot be proven safe, run `uvx xpd@latest check --plan --format json` to inspect the structured `RefactorBrief` plan and the caller location.
