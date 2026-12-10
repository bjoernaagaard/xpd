Run two Python scripts (or one script against a `since` git commit) in isolated project Python
processes and prove their `result` DataFrame, Series, array, or Polars contract output is
equivalent.

## Example

The call below proves `samples/equiv/old.py` and `samples/equiv/new.py` leave an equal `result`.

```json
{"scripts":["samples/equiv/old.py","samples/equiv/new.py"]}
```

```json
{"equivalent":true}
```

## Errors

Paths outside the project root, invalid script counts, missing `since` commits, or missing Python
runtime dependencies return structured errors.
