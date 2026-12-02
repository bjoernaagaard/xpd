Use `xpd time-series approve` in the [recorded time series review](../../time-series/#a-recorded-run).

A fix that names files outside the paths of the run in `outside` also waits for this approval. The gate fails a commit that changes an outside file the plan did not name.

Record approval before gating a fix that changes a public interface.

## Example

```console
$ xpd time-series approve --help
Record that the user said yes to a fix that changes what callers or users see, or that changes files outside the paths of the run
...
```
