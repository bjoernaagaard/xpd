Extract parameterized fix plans for judgment-based lint findings inside the project root. Each
plan lists the typed holes a caller must answer along with static AST and workspace evidence and
candidate values. It reads the source and writes nothing.

## Example

The call below extracts fix plans for `samples/pipeline/leaky.py`.

```json
{"paths":["samples/pipeline/leaky.py"]}
```

```json
{"root":"...","total_plans":4,"plans":[{"kind":"defer-import-side-effect","rule":"python/import-side-effect","file":"samples/pipeline/leaky.py"},"..."]}
```

## Errors

Paths outside the project root fail before running. When no project root is configured, the server
asks for one before calling `xpd`.
