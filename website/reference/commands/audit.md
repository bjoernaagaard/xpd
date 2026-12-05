Run `xpd audit` for a single read-only report across `xpd check`, static ledger workflows, optional `--since` regression deltas, and recorded ledger debt.

Without `--workflows`, `xpd audit` runs `xpd check` alongside the four general-purpose static workflows: `untangle`, `harden`, `optimize`, and `discover`. Pass `--workflows all` to include every registered static workflow, or pass a comma-separated list of workflow names. `xpd audit` never executes project code, never runs runtime adapters, and never writes to the ledger store.

Pass `--since <commit>` to compare both linter issues and workflow findings against an earlier commit and report newly introduced and resolved counts. Add `--fail-on-regression` in CI or local gates to exit 1 when `--since` detects net new issues or findings, or when `xpd check` reports errors without `--since`.

When a worktree has recorded ledger runs in its Duroxide store, `xpd audit` also summarizes accepted findings, accepted checklist exceptions, and open fixes for each audited workflow.

## The next command

Every report names one `next` command, so a full cleanup is a fixed loop: run `xpd audit <paths> --strict-clean`, run `next.command`, do what `next.then` says, and audit again. The order is doctor drift, `xpd check` errors and warnings, open ledger fixes, newly accepted debt, then blocking findings in `untangle`, `harden`, `discover` and `optimize`. `next` is `null` only when the tree is strict clean, and the text report ends with a `Next:` line.

## Example

```python title="example.py"
def load_count(raw):
    try:
        return parse_count(raw)
    except Exception:
        return parse_count_v1(raw)
```

```console
$ xpd audit example.py --workflows harden --format json | jq -c '{schema: .schema_version, harden: .workflows[0].findings}'
{"schema":1,"harden":0}
$ xpd enhance harden example.py --format json | jq -c '[.advice[].kind]'
["fallback-on-exception"]
```

The audit counts the findings that may stop a run. No kind of `untangle`, `harden`, `discover` or `optimize` is proven yet, so each of their findings is advice, which `xpd enhance <track>` lists and the audit leaves out.

## Exit status

A completed audit exits 0. When `--fail-on-regression` is set and a regression or `check` error is present, `xpd audit` exits 1. With `--strict-clean`, any `xpd check` error or warning, doctor drift, blocking workflow finding, open fix or newly accepted debt exits 1. Invalid arguments or unreadable inputs exit 2.
