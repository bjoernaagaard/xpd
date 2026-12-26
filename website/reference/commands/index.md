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

When `xpd find` loads `.code.vectors.bin`, it ignores vectors whose stored hash disagrees with `code_hash`. Older schema-v2 sidecars without `code_hash` remain readable and load existing `.code.vectors.bin` entries by symbol name.

Reindexing without `--write-vectors` prunes stale or removed entries from `.code.vectors.bin` while keeping current vectors, and removes the file if none remain. Re-run `xpd index <target> --write-vectors` to re-embed changed or added symbols while reusing unchanged cached vectors.

## Exit status

Exits `0` after writing the index file, and `2` when the target cannot be found or written.
