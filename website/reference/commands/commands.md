Emit the full machine-readable CLI command and argument schema as JSON.

## Examples

```console
$ xpd commands | jq -c '[.[].name] | length'
13
```

## Exit status

Exits `0`.
