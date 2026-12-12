List and filter bundled and workspace rules by package, severity, or category.

## Examples

```console
$ uvx xpd@latest catalog --builtin --rule pandas/chained-assignment --format json | jq -c '.[0] | {package, rule, severity}'
{"package":"pandas","rule":"chained-assignment","severity":"error"}
```

## Exit status

Exits `0` when the catalog prints and `2` when a rule filter or config file is invalid.
