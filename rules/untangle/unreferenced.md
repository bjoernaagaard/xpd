Dead functions and classes add maintenance burden and mislead readers searching the codebase.

## What the rule reports

Reports production definitions with no callers or external mentions across the surveyed workspace (Python, JavaScript/TypeScript, and Go).

## How to fix it

Delete the unused definition, or export it through a registered entry point if callers invoke it dynamically.
