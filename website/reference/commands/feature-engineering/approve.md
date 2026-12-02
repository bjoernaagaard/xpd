Use `xpd feature-engineering approve` in the [recorded feature review](../../feature-engineering/#recorded-stages).

A fix that names files outside the paths of the run in `outside` also waits for this approval. The gate fails a commit that changes an outside file the plan did not name.

Pass the ID of a fix whose interface change has been approved.

## Example

```console
$ xpd feature-engineering approve --help
Record that the user said yes to a fix that changes what callers or users see, or that changes files outside the paths of the run
...
```
