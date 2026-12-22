Lint Python and configured non-Python files inside the project root without modifying any file.
Returns structured diagnostics, fixability counts, and fix-plan kinds.

## Example

The call below lints `samples/good.py` and reports zero issues.

```json
{"paths":["samples/good.py"]}
```

```json
{"fixed":0,"fixable":0,"skipped":0,"issues":[]}
```

## Errors

Paths outside the project root and invalid rule or severity selectors return tool results with `isError: true` before
scanning.
