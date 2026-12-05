Record the current commit, paths, project checks, benchmark workload, and optional baseline `--pytest-capture MANIFEST`. Start from a clean tracked tree.

Run `xpd optimize start . --check "your-project-check" --bench "your-workload" [--pytest-capture BASE.json]`.

## Example

```console
$ xpd optimize start --help | sed -n '/^Usage:/p'
Usage: xpd optimize start [OPTIONS] [PATHS]...
```
