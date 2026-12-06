Passing a literal keyword argument that matches the called library symbol's default value adds noise without changing behavior.

## What the rule reports

Reports literal Python keyword arguments that equal the default recorded in xpd's bundled library index.

## How to fix it

Remove the redundant keyword argument unless keeping it explicit clarifies a critical invariant.
