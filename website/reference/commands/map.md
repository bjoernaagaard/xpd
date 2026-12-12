Print a deterministic structural map of Python modules, resolved direct importers, entrypoints, and cleanup leads.

## Examples

```python title="clean.py"
def positive_total(values: list[int], offset: int) -> int:
    return sum(v for v in values if v > 0) + offset
```

```console
$ uvx xpd@latest map clean.py --format json | jq -c '{total_files, total_lines, total_statements}'
{"total_files":1,"total_lines":2,"total_statements":2}
```

## Exit status

Exits `0` after printing the map, and `2` when `xpd` cannot read the target paths.
