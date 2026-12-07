Print a deterministic structural map of Python modules, resolved direct importers, entrypoints, and cleanup leads.

## Examples

```console
$ xpd map src/ --format text
```

```console
$ xpd map src/ --format json | jq '{total_files, orphaned: .leads.orphaned, cycles: .leads.cycles}'
```

## Exit status

Exits `0` after printing the map, and `2` when `xpd` cannot read the target paths.
