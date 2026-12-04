Use `xpd modeling gate` in a [recorded model review](../../modeling/#recorded-stages).

Commit the fix and pass its ID. It must preserve passing checks and avoid increasing the finding count. A cited finding must disappear. A design fix uses `"goal": "design"`, cites `questions` and edits a file owning a cited question.

## Example

```console
$ xpd modeling gate --help
Gate a fix: run the checks, time `--bench` when set, count lines and compare the findings with the commit before it. Exit 1 when the fix is not kept

Usage: xpd modeling gate [OPTIONS] <FIX>

Arguments:
  <FIX>

Options:
      --working-tree     Gate current working-tree changes as a snapshot without committing
      --staged           Gate only staged index changes as a snapshot without committing
      --commit <REV>     Gate this one commit against its parent, leaving out what other writers commit or edit in the same checkout
      --format <FORMAT>  Output format. Default: text on a terminal, json otherwise [possible values: text, json]
  -h, --help             Print help
```
