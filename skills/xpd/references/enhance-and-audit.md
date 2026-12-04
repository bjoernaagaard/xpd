# Audits, enhance tracks, benchmarks, rules, and doctor

Read this file when running `xpd audit`, `xpd enhance` (`untangle`, `harden`, `discover`),
`xpd optimize`, `xpd rules`, `xpd equiv`, or `xpd doctor`.

## `xpd audit`

The audit reads check issues, static workflow findings and open ledger fixes without
executing project code. Choose the gate for the question at hand.

| Question | Command | Failure condition |
| --- | --- | --- |
| Is the current tree clean? | `xpd audit <paths> --strict-clean --format json` | Any check issue, workflow finding, open fix or newly accepted debt. Use this gate to finish a full cleanup. |
| Did the change introduce findings? | `xpd audit <paths> --since <commit> --fail-on-regression --format json` | New check issues or workflow findings relative to the commit. |
| Did the ledger gain exceptions? | `xpd audit <paths> --fail-on-debt-increase --format json` | Newly accepted findings or checklist exceptions since the previous run. Add `--since <commit>` to compare against runs finished at or before that commit. |

## `xpd enhance` coordinator and four tracks

Triage all four tracks in one command (`xpd enhance <paths> --format json`) or run a durable
multi-track coordinator:

```sh
xpd enhance start <paths> --format json
xpd enhance select <run> --workflows harden,untangle
xpd enhance advance <run> --note "<summary>"
xpd enhance status <run> --format json
```

Go, Rust, JavaScript, and TypeScript use source analysis without Python `xpd check` rules.

| Track | Command | Key findings and special gates |
| --- | --- | --- |
| `untangle` | `xpd enhance untangle <paths> --limit 0 --format json` | Coupling (`--map` for Python, Go, Rust, JS, TS), copies, near copies, `look-alike` functions, classes and modules that share most of their code, parameters or name words, pass-through wrappers, `symbol-alias`, `getattr-shim`, `parameter-alias`, `defensive-coercion`, `reexport-hop`, dead or facade modules. Supports `--move <from> <to>`, `--inline-facade <file>` (`--apply`), and goals `shorter` or `design`. |
| `harden` | `xpd enhance harden <paths> --limit 0 --format json` | Silent failures (`swallowed-exception`, `import-fallback`, `dual-key-fallback`, `fallback-on-exception`), fixed waits (`sleep-or-retry`), and skipped or flaky tests. Determinism gate runs `--check` twice and requires identical exit code and stdout SHA-256. See `xpd api xpd/recipe/reliability`. |
| `discover` | `xpd enhance discover <paths> --limit 0 --format json` | Plain-text searchability (`name-collision`, `generic-verb-name`, `vague-module-name`, `import-alias`, `wildcard-import`, `hasattr-probe`, `interpolated-key`, `error-message-prefix`). Renames that introduce a `name-collision` fail the gate. |
| `optimize` | `xpd optimize <paths> --limit 0 --format json` | CPU, memory, and I/O waste (`repeated-call`, `repeated-mask`, `redundant-key-check`, `loop-invariant-call`, `linear-scan-in-loop`). Pass `--bench "<workload>"` and/or `--adapter perf.py` (`workloads()`, optional `targets()`, optional `comparators()`), with goals `faster`, `both`, or `design`. Follow honest-performance discipline: separate baseline speedup from target adequacy, track strong comparator gaps, hardware or cgroup ceilings, `p95` tail latency, loaded-code verification, and negative or abandoned results. |

Use `--limit 0` for complete track listings. When a limit hides findings, the command warns
on stderr and reports `"truncated": true`, `shown` and `total` in JSON.

With pre-existing tracked edits, start the ledger from the working tree, for example
`xpd enhance untangle start <paths> --working-tree --check "<command>"`. Gate each fix with
`xpd enhance untangle gate <fix-id> --working-tree`. Use `--staged` on the gate when the
index isolates the fix. Preserve existing edits in both the index and the working tree.

In a checkout where other writers commit, gate each fix with
`xpd enhance untangle gate <fix-id> --commit <rev>`. The gate compares that one commit with
its parent, so commits and uncommitted edits of other writers stay out of the verdict. The
checks run in a copy of the commit when the checkout differs from it, and a check that the
parent commit already fails is reported without rejecting the fix. Findings that outside
commits added do not block `finish`, and `xpd audit --strict-clean` still reports them.

## Rule interactions

When two xpd rules pull in different directions, the higher level wins.

| Level | Rules | Example |
| --- | --- | --- |
| 1 | An optimized operation of a library such as pandas or NumPy, which `xpd optimize` reports | `redundant-key-check` wins over `merge-without-validate` |
| 2 | A clean code rule of a library pack | `pandas/inline-column-list` |
| 3 | A rule of the `python` pack, about the standard library | `python/function-too-large` |

`.github/scripts/check_rule_conflicts.py` fails when a rule page recommends code that a higher level reports.

| Finding or edit | Findings it can introduce | Plan the fix |
| --- | --- | --- |
| `mixed-responsibilities` | `single-use-module`, `orphaned-module`, `reexport-hop` | Move related code to a module its callers already use. Update imports directly. |
| `copy`, `near-copy`, `look-alike` | `volatile-import`, `constant-parameter`, `one-caller-parameter`, `pass-through` | Put shared behavior with its owner, redirect callers and parameterize only values that vary across callers. |
| `one-value-branch` or inlining helpers | `python/function-too-large`, `python/module-too-large`, `python/multi-line-call-argument` | Simplify the branch and check caller size and call layout before inlining the body. |
| `loop-invariant-call`, `matrix-reduced` | `default-argument`, structural findings in `untangle` | Compute reusable values where their inputs are stable. Keep the existing interface where possible and rescan the surrounding code. |

## `xpd rules`, `xpd equiv`, and `xpd doctor`

- `xpd rules outline <paths> --format json`: map classes, functions, and imports before reading
  large files.
- `xpd rules run --pattern '<code>' <paths> --json`: run structural ast-grep queries or rewrites
  (also `xpd rules new` and `xpd rules test` for custom packs).
- `xpd equiv script.py --since HEAD` (or `old.py new.py`): execute both versions and prove the
  resulting pandas `DataFrame` or `Series` named `result` matches.
- `xpd doctor [--kind <kind>] [--tools ruff,ty,pytest] [--check] --format json`: audit
  `pyproject.toml` Ruff, ty, and pytest settings against xpd's profile (`--tools` scopes to a
  subset, `--check` exits 1 on drift, and `--apply` runs only when the user asks to edit config).
