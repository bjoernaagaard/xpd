An error message that starts with a value has no fixed words at its start, so a line copied from a log does not search back to the raise. Start the message with fixed words, and put the values after them.

```diff lang="python"
 def require_column(columns: list[str], column: str) -> None:
     if column not in columns:
-        msg = f"{column}: missing from the frame"
+        msg = f"Column missing from the frame: {column}"
         raise KeyError(msg)
```

## What the rule reports

The rule reports an f-string that starts with a `{...}` value when it is either:

- The first argument of the exception in a `raise` statement, or
- Assigned to a variable immediately before `raise Exc(var)` in the same block without an intervening reassignment (the Ruff `EM102` idiom).

The rule leaves alone:

- An opaque message variable not assigned from a leading-interpolation f-string in the same block.
- An f-string that starts with fixed words, such as `f"Column missing: {column}"`.

## How to fix it

Run `xpd check --plan` and `xpd check --apply-plan` (or MCP `fix_plan` and `fix_apply_plan`) to apply a parameterized fix plan with your chosen prefix.

A search for a line from a log uses its start, such as `price: missing from the frame`. With the
value first, that text is in no source file, and a search for the fixed part alone also finds
every other message that shares those words. With fixed words first, the start of every message
from this raise is the same text as the source, and one search finds the raise.
