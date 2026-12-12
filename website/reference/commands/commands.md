Emit the full machine-readable CLI command and argument schema as JSON.

## Examples

```console
$ uvx xpd@latest commands | jq -c '[.[].name] | length'
15
```

## Exit status

Exits `0`.
