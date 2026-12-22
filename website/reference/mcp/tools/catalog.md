List and filter bundled and project lint rules by package, rule selector, severity, or category,
optionally including full Markdown rule documentation via `include_doc: true`.

## Example

The call below returns the metadata and Markdown documentation for `pandas/chained-assignment`.

```json
{"rules":["pandas/chained-assignment"],"include_doc":true}
```

```json
{"total":1,"rules":[{"package":"pandas","rule":"chained-assignment","doc":"..."}]}
```

## Errors

Invalid severity or category arguments return a tool result with `isError: true`.
