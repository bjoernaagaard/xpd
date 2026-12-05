Compare against the starting commit. An open fix, a new finding without an accepted reason, an unanswered checklist item, or a blocked/unacknowledged `--pytest-capture` workload change causes exit 1.

Run `xpd optimize finish [--pytest-capture AFTER.json [--ack-workload DIGEST --reason TEXT]]`.

## Example

```console
$ xpd optimize finish --help | sed -n '/^Usage:/p'
Usage: xpd optimize finish [OPTIONS]
```
