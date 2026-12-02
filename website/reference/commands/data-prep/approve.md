Record approval for a planned fix that changes the interface. Approve after the user agrees to the change.

A fix that names files outside the paths of the run in `outside` also waits for this approval. The gate fails a commit that changes an outside file the plan did not name.

See the [recorded run](../../data-prep/#a-recorded-run) for how to use `xpd data-prep approve`.

## Example

```console
$ xpd data-prep approve --help
Record that the user said yes to a fix that changes what callers or users see, or that changes files outside the paths of the run
...
```
