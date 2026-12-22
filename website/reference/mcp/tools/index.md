Index a local Python package or file inside the project root (including single-underscore private
definitions by default, overridable with `include_private`), or an installed `.venv` package, into
a schema-v2 JSON sidecar under `.xpd/indexes/`. Passing `write_vectors: true` writes companion
`EmbeddingGemma` text vectors and `.code.vectors.bin` code-retrieval vectors so `find` (`query`,
`code`, `similar_to`) and `untangle/default-argument` discover APIs and clones without importing
target code.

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
tool results with `isError: true`.
