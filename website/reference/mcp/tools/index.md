Index a local Python package or file inside the project root, or an installed `.venv` package,
into a schema-v2 JSON sidecar under `.xpd/indexes/` so `find` and `untangle/default-argument`
discover its API without importing target code.

## Example

The call below indexes `samples/good.py` into a sidecar JSON index.

```json
{"target":"samples/good.py"}
```

```json
{"schema_version":2,"package":"good","entries":"...","output":"..."}
```

## Errors

Empty targets, paths outside the project root, and packages missing from disk and `.venv` return
MCP errors.
