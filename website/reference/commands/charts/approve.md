Record that the user said yes to a fix whose plan sets `changes_interface`. The gate refuses such a fix until then, so an agent asks the user first and runs this only after a yes.

A fix that names files outside the paths of the run in `outside` also waits for this approval. The gate fails a commit that changes an outside file the plan did not name.

The [`xpd charts`](../../charts/#a-recorded-run) page shows a whole run.

## Example

```console
$ xpd charts approve --help
...
```
