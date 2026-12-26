Index a local Python package or installed `.venv` package into a schema-v2 sidecar under `.xpd/indexes/` for `xpd find` and `untangle/default-argument`.

## Examples

```python title="mykit.py"
def daily_drawdown(pnl: list[float], window: int = 20) -> float:
    """Compute rolling peak-to-trough drawdown."""
    return 0.0
```

```console
$ uvx xpd@latest index mykit.py --format json | jq -c '{schema_version, package, entries}'
{"schema_version":2,"package":"mykit","entries":1}
```

## Code vector freshness

Local schema-v2 sidecars record an optional `code_hash` on each indexed function and class entry (a hex FNV-1a hash of the symbol name and source body) matching the companion `.code.vectors.bin` table.

- **Stale vector rejection and pruning.** When `xpd find` loads `.code.vectors.bin`, any vector whose stored hash disagrees with the entry's `code_hash` is ignored. Reindexing without `--write-vectors` prunes stale or removed entries from an existing `.code.vectors.bin` while keeping still-current vectors, and removes the file if none remain.
- **Legacy compatibility.** Older schema-v2 sidecars that omit `code_hash` remain readable; their existing `.code.vectors.bin` entries continue to load by symbol name.
- **Refreshing vectors.** Re-run `xpd index <target> --write-vectors` to re-embed changed or added symbols while reusing unchanged cached vectors.

## Exit status

Exits `0` after writing the index file, and `2` when the target cannot be found or written.
