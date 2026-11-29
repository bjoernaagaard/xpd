Coercing a parameter in place with `if isinstance(param, ...): param = ...` lets two representations of the same concept spread through internal functions. Convert once at the system boundary and accept one canonical type everywhere inside.

```diff lang="python"
-def read_invoice(path: str | Path) -> str:
-    if isinstance(path, str):
-        path = Path(path)
+def read_invoice(path: Path) -> str:
     return path.read_text()
```

## What the rule reports

The rule reports a function that checks `isinstance(param, ...)` on one of its own parameters and immediately reassigns `param` in place using a constructor or conversion call (`if isinstance(param, str): param = Path(param)` or `param = Path(param) if isinstance(param, str) else param`).

The rule leaves alone the cases in the list:

- Type-narrowing dispatch across sum types (`if isinstance(node, Leaf): ... elif isinstance(node, Branch): ...`).
- Validation guards (`if not isinstance(x, int): raise TypeError(...)`).
- Boundary parser functions that take raw input and return a new typed object without mutating the parameter in place.

## How to fix it

xpd has no automatic fix, so make the change by hand.

Narrow the function signature to the single canonical type, convert raw strings or dicts once at the outermost entry point, and delete the in-place `isinstance` coercion.
