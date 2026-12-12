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

## Exit status

Exits `0` after writing the index file, and `2` when the target cannot be found or written.
