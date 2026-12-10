Build a deterministic structural map of Python modules, resolved imports and importers,
entrypoints, oversized modules, orphaned modules, import cycles, and duplicate clones without
importing Python.

## Example

The call below maps `samples/good.py`.

```json
{"paths":["samples/good.py"]}
```

```json
{"schema_version":1,"total_files":1,"files":["..."]}
```

## Errors

Paths outside the project root return MCP errors before scanning.
