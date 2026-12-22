Run a read-only static audit aggregating `check` diagnostics and optional `since` git regression
deltas. Returns `strict_clean`, severity totals, regressions, and structured `next` (`tool`,
`arguments`, `then`) driving the cleanup loop until `next` is null.

## Example

The call below audits `samples/good.py` under `strict_clean: true` and confirms zero blocking
issues.

```json
{"paths":["samples/good.py"],"strict_clean":true}
```

```json
{"schema_version":1,"strict_clean":true,"regression":false,"next":null}
```

## Errors

Paths outside the project root or unknown `since` commits return tool results with `isError: true`.
