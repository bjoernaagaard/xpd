Use `xpd feature-engineering gate` in the [recorded feature review](../../feature-engineering/#recorded-stages).

Commit the fix and pass its ID. A mechanical fix removes a cited finding without increasing the finding count. A design fix changes a file that owns a cited item. Both rerun passing checks and compare compatible fold protocols. Kept edits can reopen answers.

## Example

```console
$ xpd feature-engineering gate --help
Gate a fix: run the checks, time `--bench` when set, count lines and compare the findings with the commit before it. Exit 1 when the fix is not kept

Usage: xpd feature-engineering gate [OPTIONS] <FIX>

Arguments:
  <FIX>

Options:
      --working-tree     Gate current working-tree changes as a snapshot without committing
      --staged           Gate only staged index changes as a snapshot without committing
      --commit <REV>     Gate this one commit against its parent, leaving out what other writers commit or edit in the same checkout
      --format <FORMAT>  Output format. Default: text on a terminal, json otherwise [possible values: text, json]
  -h, --help             Print help
```
