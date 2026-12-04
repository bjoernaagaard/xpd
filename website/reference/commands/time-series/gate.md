Use `xpd time-series gate` in the [recorded time series review](../../time-series/#a-recorded-run).

Gate one committed fix on project checks and the recorded findings. A design fix must edit a file that owns a named checklist item.

## Example

```console
$ xpd time-series gate --help
Gate a fix: run the checks, time `--bench` when set, count lines and compare the findings with the commit before it. Exit 1 when the fix is not kept

Usage: xpd time-series gate [OPTIONS] <FIX>

Arguments:
  <FIX>

Options:
      --working-tree     Gate current working-tree changes as a snapshot without committing
      --staged           Gate only staged index changes as a snapshot without committing
      --commit <REV>     Gate this one commit against its parent, leaving out what other writers commit or edit in the same checkout
      --format <FORMAT>  Output format. Default: text on a terminal, json otherwise [possible values: text, json]
  -h, --help             Print help
```
