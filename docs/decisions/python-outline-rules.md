# Replace the bundled ast-grep outline rules for Python

Status. Accepted.

`src/outline/python.yml` holds xpd's own outline rules in the ast-grep outline schema. The bundled Python rules drop parenthesized imports, decorators, multiline parameters and the leading underscore that makes a name private. The dataflow graph of `xpd data-prep` and `xpd feature-engineering` reads Hamilton nodes and pipeline steps from the same items, so a function keeps its decorators and parameters as members, and a private function is kept with `isExported` false.

Consequences. A `field` on `inside` checks only the first child of that field, so the import rules exclude the module name instead of selecting the imported names through `inside`.

Evidence. See `src/outline/python.yml` and `src/outline.rs`.
