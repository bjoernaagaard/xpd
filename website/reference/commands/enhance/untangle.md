Run `xpd enhance untangle` to find pieces that change together in separate modules, needless links between modules, and dead weight across a codebase.

| Group | Finding kinds |
| --- | --- |
| Hidden links | `copy`, `near-copy`, `look-alike`, `changes-together` |
| Needless links | `volatile-import`, `import-cycle` |
| Surplus | `parameter-alias`, `default-argument`, `unreferenced`, `constant-parameter`, `orphaned-module`, `single-use-module` |
| Special cases | `one-caller-parameter` |

`unreferenced` reports a Python function or class only when nothing reaches it: no surveyed code, no entry point, no documentation, notebook or Python file elsewhere in the repository that names it, and no string that calls it, such as a doctest.

`unreferenced` blocks a recorded run and `xpd audit --strict-clean`, because an oracle that can prove a finding wrong labelled its findings and at least 90% were right. Every other finding of this track is advice: a fix may name one, and no run or audit has to clear one.

Run `xpd enhance untangle --questions` to read the six structural questions and the facts that inform them, pass `--all-modules` to `start` to review every module against them, or run `xpd enhance untangle <paths> --map` to print a Mermaid module coupling and health map for Python, Go, Rust, JavaScript, and TypeScript trees, including mixed selections (add `--format json` for structured nodes, edges, and hidden links). The supported fix goals are `shorter` and `design`.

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
2. **List**: read the stable ID of each finding with `xpd enhance untangle . --format json`.
3. **Plan**: record the ordered fixes, each naming the findings it removes, using `xpd enhance untangle plan plan.json`.
4. **Approve**: record approval for an interface change with `xpd enhance untangle approve fix-id`.
5. **Gate**: commit one fix and run `xpd enhance untangle gate fix-id`.
6. **Drop**: return to the run's current commit and record a reason with `xpd enhance untangle drop fix-id --reason "reason"`.
7. **Status**: show the current run, its recorded answers, and the next stage with `xpd enhance untangle status`.
8. **Finish**: compare against the starting commit with `xpd enhance untangle finish`. An open fix causes exit 1. Advice that is left needs no reason.

## Example

```console
$ xpd enhance untangle --questions --format json | jq -c '{facts: (.facts | length), questions: (.questions | length)}'
{"facts":2,"questions":6}
```

## Exit status

A successful list or recorded stage exits 0. A rejected gate or a finish with an open fix exits 1. Invalid input exits 2.
