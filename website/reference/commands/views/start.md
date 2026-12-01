Start a recorded view, map, and layout review run. xpd records the checked-out commit, the paths, each `--check` command, and an optional `--adapter` (a Python file defining `figures()` or a shell command printing normalized JSON). The tracked files must match the commit, and an unfinished run is kept unless you pass `--restart`.

## Example

```console
$ xpd views start --help
...
```
