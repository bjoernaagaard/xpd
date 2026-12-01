Use `xpd feature-engineering drop` in the [recorded feature review](../../feature-engineering/#recorded-stages).

Restore the last kept commit before dropping the fix. Pass the fix ID and supply `--reason`.

## Example

```console
$ xpd feature-engineering drop --help
Record that a fix was given up, after its files were restored
...
```
