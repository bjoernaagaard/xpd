Build a deterministic structural map of Python modules, resolved imports and importers,
entrypoints, oversized modules, orphaned modules, import cycles, duplicate clones, and pandas
pipelines of steps without importing Python. `pipelines` has the shape of
[`xpd map`](../../../commands/map/#pipelines).

## Example

The call below maps `samples/good.py`.

```json
{"paths":["samples/good.py"]}
```

```json
{"schema_version":1,"total_files":1,"files":["..."]}
```

## Errors

Paths outside the project root return tool results with `isError: true` before scanning.
