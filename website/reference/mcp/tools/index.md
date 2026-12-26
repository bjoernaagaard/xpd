Index a local Python package or file inside the project root (including single-underscore private
definitions by default, overridable with `include_private`), or an installed `.venv` package, into
a schema-v2 JSON sidecar under `.xpd/indexes/`. Passing `write_vectors: true` writes companion
`EmbeddingGemma` text vectors and `.code.vectors.bin` code-retrieval vectors so `find` (`query`,
`code`, `similar_to`) and `untangle/default-argument` discover APIs and clones without importing
target code.

## Code vector freshness

Local schema-v2 sidecars record an optional `code_hash` on each indexed function and class entry
(a hex FNV-1a hash of the symbol name and source body) matching `.code.vectors.bin`.

When `find` loads `.code.vectors.bin`, it skips vectors whose stored hash disagrees with
`code_hash`. Older schema-v2 sidecars without `code_hash` remain supported and load existing
`.code.vectors.bin` entries by symbol name.

Reindexing with `write_vectors: false` (the default) prunes stale or removed entries from
`.code.vectors.bin` while keeping current vectors, and removes the file if none remain. Re-run
`index` with `write_vectors: true` (or CLI `xpd index <target> --write-vectors`) to embed changed
or new symbols while reusing unchanged cached vectors.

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
