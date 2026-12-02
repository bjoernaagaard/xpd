Record approval for a fix that changes what callers or users see.

A fix that names files outside the paths of the run in `outside` also waits for this approval. The gate fails a commit that changes an outside file the plan did not name.

Run `xpd enhance harden approve fix-id`.

## Example

```console
$ xpd enhance harden approve --help | sed -n '/^Usage:/p'
Usage: xpd enhance harden approve [OPTIONS] <FIX>
```
