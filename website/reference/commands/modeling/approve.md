Use `xpd modeling approve` in a [recorded model review](../../modeling/#recorded-stages).

A fix that names files outside the paths of the run in `outside` also waits for this approval. The gate fails a commit that changes an outside file the plan did not name.

Pass the ID of a planned fix after the owner approves its interface change.

## Example

```console
$ xpd modeling approve --help
Record that the user said yes to a fix that changes what callers or users see, or that changes files outside the paths of the run
...
```
