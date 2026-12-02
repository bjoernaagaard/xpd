Use `xpd math-opt approve` during a [recorded optimization review](../../math-opt/#recorded-stages).

A fix that names files outside the paths of the run in `outside` also waits for this approval. The gate fails a commit that changes an outside file the plan did not name.

Record approval for a planned change to an interface before its gate.

## Example

```console
$ xpd math-opt approve --help | head -n 1
Record that the user said yes to a fix that changes what callers or users see, or that changes files outside the paths of the run
```
