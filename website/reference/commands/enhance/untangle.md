Run `xpd enhance untangle` to find pieces that change together in separate modules, needless links between modules, and dead weight across a codebase.

| Group | Finding kinds |
| --- | --- |
| Hidden links | `copy`, `near-copy`, `look-alike`, `changes-together` |
| Needless links | `volatile-import`, `import-cycle` |
| Surplus | `parameter-alias`, `default-argument`, `unreferenced`, `constant-parameter`, `orphaned-module`, `single-use-module` |
| Special cases | `one-caller-parameter` |

Only `unreferenced` counts toward a recorded run and `xpd audit --strict-clean`. xpd lists every other kind as advice, which no run has to clear. In a measurement on urllib3 and PUDL, 39 of 43 `unreferenced` findings named code that nothing else used. No other kind reached 90%.

A module with a finding gets six structural checklist items. Run `xpd enhance untangle --questions` to read the questions and the facts that inform them, or `xpd enhance untangle <paths> --map` to print a Mermaid module coupling and health map for Python, Go, Rust, JavaScript, and TypeScript trees, including mixed selections (add `--format json` for structured nodes, edges, and hidden links). The supported fix goals are `shorter` and `design`.

For mechanical Python cleanups, preview diffs with `xpd enhance untangle --move <from> <to>` or `xpd enhance untangle --inline-facade <file>` and pass `--apply` to write the validated changes.

A `shorter` fix requires a lower line count. For a data script refactor, run `xpd equiv` on the old and new versions and record the result in the fix commit.

## Recorded run

```mermaid
stateDiagram-v2
    [*] --> start: xpd enhance untangle start --check
    start --> plan: xpd enhance untangle plan (findings, goals, answered)
    plan --> gate: edit and commit
    gate --> plan: kept (checks pass, <= findings, goal met)
    gate --> drop: failed gate
    drop --> plan
    plan --> [*]: xpd enhance untangle finish (all items settled)
```

1. **Start**: record the current commit, paths, and project checks from a clean tracked tree with `xpd enhance untangle start . --check "your-project-check"`.
2. **List**: read stable finding IDs and checklist item IDs with `xpd enhance untangle . --format json`.
3. **Plan**: record ordered fixes, accepted findings, and checklist verdicts (`pass`, `na`, or `accepted`) with reasons using `xpd enhance untangle plan plan.json`.
4. **Approve**: record approval for an interface change with `xpd enhance untangle approve fix-id`.
5. **Gate**: commit one fix and run `xpd enhance untangle gate fix-id`. A `design` fix must edit a file that owns a cited checklist item.
6. **Drop**: return to the run's current commit and record a reason with `xpd enhance untangle drop fix-id --reason "reason"`.
7. **Status**: show the current run, its recorded answers, and the next stage with `xpd enhance untangle status`.
8. **Finish**: compare against the starting commit with `xpd enhance untangle finish`. An open fix, a new finding without an accepted reason, or an unanswered checklist item causes exit 1.

## Example

```console
$ xpd enhance untangle --questions --format json | jq -c '{facts: (.facts | length), questions: (.questions | length)}'
{"facts":2,"questions":6}
```

## Exit status

A successful list or recorded stage exits 0. A rejected gate or a finish blocked by findings or checklist items exits 1. Invalid input exits 2.
