Record that the user said yes to a presentation table fix whose plan sets `changes_interface`. The gate refuses such a fix until approval is recorded.

A fix that names files outside the paths of the run in `outside` also waits for this approval. The gate fails a commit that changes an outside file the plan did not name.

## Example

```console
$ xpd tables approve --help
...
```
