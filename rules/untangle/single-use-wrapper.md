A thin wrapper function called from only one place adds indirection without reuse.

## What the rule reports

Reports undecorated top-level production Python functions whose body is a single call delegating at least one parameter (and not a pure pass-through already handled by `python/pass-through-function`) when the function has exactly one call site across the surveyed workspace and is not referenced dynamically or as a callback.

## How to fix it

Inline the wrapped call at its sole call site and delete the wrapper function. Run `xpd check --plan --format json` to inspect the structured `RefactorBrief` plan and the caller location.
