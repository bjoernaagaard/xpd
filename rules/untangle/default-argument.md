Passing a literal keyword argument that matches the called library symbol's default value adds noise without changing behavior.

## What the rule reports

Reports literal Python keyword arguments that equal the default from imported workspace functions and constructors, bundled library signatures, or installed sidecar indexes. Scan the provider package and callers together to check fresh source without writing an index. Public package re-exports resolve to their definitions.

## How to fix it

Remove the redundant keyword argument unless keeping it explicit clarifies a critical invariant.
